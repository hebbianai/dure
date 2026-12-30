use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

use dure_app::{
    AgentProviderPromptTargetV1, AgentProviderRegistry, AgentSpawnStartupGateKindV1,
    WorkflowPromptActivityFailureV1, WorkflowPromptActivityFutureV1,
    WorkflowPromptActivityObservationRequestV1, WorkflowPromptActivityObserver,
    WorkflowPromptActivityReceiptV1, WorkflowPromptActivityStateV1, WorkflowPromptDeliverer,
    WorkflowPromptDeliveryEvidenceV1, WorkflowPromptDeliveryFailureV1,
    WorkflowPromptDeliveryFutureV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1, WorkflowSessionLaunchFailureV1,
    WorkflowSessionLaunchFutureV1, WorkflowSessionLaunchReceiptV1, WorkflowSessionLaunchRequestV1,
};
use dure_session_runtime::workflow_launch::started_hosts;
use hmux_client::{
    FreshAgentPromptDelivery, LocalSessionCatalog, LocalSessionObserver,
    ManagedCreateAdvanceResolution, ManagedCreateFailureDisposition, ManagedSessionCreator,
    ObserverAttachOptions, ObserverEvent, PresentationCheckpointPredecessor, ProcessDescriptor,
    ProviderConversationIdentitySeed, ProviderStateEnvironment, SessionClass, SessionDescriptor,
    SessionFence, SessionLifecycle, SessionSelector, TerminalSurfaceAttachment,
};

#[cfg(test)]
use hmux_client::{MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION, ManagedCreateRequest};

use crate::first_prompt::FirstPrompt;

const PROMPT_DELIVERY_TIMEOUT: Duration = Duration::from_secs(30);
const PROMPT_ACTIVITY_TIMEOUT: Duration = Duration::from_secs(5);
/// Codex reports its first turn, or its sign-in screen, within seconds of
/// launch. The bound matters only when the Host shows neither.
const LAUNCH_PROMPT_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);
const MANAGED_CREATE_PENDING_CODE: &str = "hmux_managed_create_pending";

mod checkout;
mod limit_menu;
pub(crate) use checkout::launch_independent;
mod managed_create;
pub(crate) use managed_create::managed_create_request;

#[derive(Clone)]
pub(crate) struct HmuxWorkflowSessionLauncher {
    runtime_executable: PathBuf,
    discovery_root: PathBuf,
    /// The Host of each session its runtime started, in memory only.
    started: Arc<started_hosts::StartedHosts>,
}

/// Ephemeral provider-state material stays in the control-plane adapter and
/// never enters the durable workflow request. Both production and tests use
/// this one port, so credential launches cannot bypass lifecycle injection.
pub(crate) trait CredentialAwareWorkflowSessionLauncher: Send + Sync {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: ProviderStateEnvironment,
        presentation_predecessor: Option<PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1;

    /// `agent` runs in `session` now, just launched (#2843): it has the
    /// Host this launcher's runtime started for it, and no other. A launcher
    /// that starts no Host keeps nothing.
    fn give_started_host(&self, _agent: &str, _session: &WorkflowSessionGenerationV1) {}

    /// The Host of `agent`'s session `generation`, when this launcher's
    /// runtime started it for the agent: none for any other.
    fn started_host(
        &self,
        _agent: &str,
        _generation: &started_hosts::Generation,
    ) -> Option<ProcessDescriptor> {
        None
    }

    /// The one agent given this exact Host, if any.
    fn agent_of_host(&self, _host: &ProcessDescriptor) -> Option<dure_app::AgentIdV1> {
        None
    }

    /// The Hosts this launcher's runtime started and gave agents, for the
    /// backend that replaces this one.
    fn started_hosts_to_carry(&self) -> Vec<started_hosts::Carried> {
        Vec::new()
    }

    /// The Hosts the backend this one replaced gave its agents, taken as
    /// [`started_hosts::StartedHosts::take_carried`] says. How many it took.
    fn take_carried_hosts(&self, _carried: Vec<started_hosts::Carried>) -> usize {
        0
    }

    /// Tell the Host that the provider just launched into `session` stops at
    /// a first-run prompt before it reads any input, so its agent runtime
    /// state carries `input_required` instead of a merely waiting agent. A
    /// launcher without a Host projection accepts the report and keeps nothing.
    fn report_startup_gate(
        &self,
        _session: WorkflowSessionGenerationV1,
        _gate: AgentSpawnStartupGateKindV1,
    ) -> StartupGateReportFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    /// Watch the Host's agent state for the session just launched into
    /// `session` until the provider either takes up the prompt its launch
    /// command carried or asks a person for input first. `watch` says what a
    /// first turn proves for this provider. `None` claims nothing: the Host
    /// showed neither in time or could not be observed. A launcher without a
    /// Host projection observes nothing.
    fn observe_launch_prompt(
        &self,
        _session: WorkflowSessionGenerationV1,
        _watch: LaunchPromptWatch,
    ) -> LaunchPromptObservationFuture<'_> {
        Box::pin(async { None })
    }

    /// Follow the first prompt the Host of `session` holds until the Host has
    /// typed it, let it go or stopped. A launcher without a Host projection
    /// has none that says.
    fn follow_first_prompt(&self, _session: WorkflowSessionGenerationV1) -> FirstPromptFuture<'_> {
        Box::pin(async { FirstPrompt::NotSaid })
    }
}

pub(crate) type FirstPromptFuture<'a> = Pin<Box<dyn Future<Output = FirstPrompt> + Send + 'a>>;

pub(crate) type StartupGateReportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// What the Host's agent state says about the provider's first prompt, whether
/// the launch command carried it or the Host typed it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LaunchPromptObservation {
    /// The provider started a turn: it took the prompt up.
    TakenUp,
    /// The provider asks a person for input before its first turn, so it is
    /// stopped ahead of the prompt, at the gate it names.
    InputRequired(Option<hmux_client::AgentStartupGate>),
    /// The Host raised a first-run question the launch asked for, which holds
    /// the provider before it reads anything (`first_run_prompt`).
    FirstRunPrompt,
    /// The Host raised the provider's silence since its start, which nothing
    /// it reads explains (`start_held`).
    StartHeld,
}

/// What the start of a provider's first turn proves about its launch prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LaunchPromptWatch {
    /// The turn start is the prompt taken up. Codex asks for sign-in before
    /// it starts any turn, so a turn means it is signed in.
    TurnStart,
    /// The turn start counts once it has stood this long without the provider
    /// asking a person for input. Claude opens the turn before it reads its
    /// login and ends that same turn at sign-in when the login is missing or
    /// expired.
    TurnStartUnrefusedFor(Duration),
    /// The Host's own wait for what the provider's own state says stands in
    /// the way of its start, which it raises at most this long from now, over
    /// a brief it holds. A turn start shows the provider got past it.
    StartWaitWithin(Duration),
}

pub(crate) type LaunchPromptObservationFuture<'a> =
    Pin<Box<dyn Future<Output = Option<LaunchPromptObservation>> + Send + 'a>>;

/// Every first-run prompt is a question to the person: the provider waits and
/// needs input. The gate's kind stays in the spawn receipt because the Host
/// projection is provider-neutral.
fn startup_gate_report() -> hmux_client::AgentStateReport {
    hmux_client::AgentStateReport {
        approval_request: None,
        question_request: None,
        progress: None,
        identity_only: false,
        activity: hmux_client::AgentRuntimeActivity::Waiting,
        attention: hmux_client::AgentRuntimeAttention::InputRequired,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compaction: None,
    }
}

impl HmuxWorkflowSessionLauncher {
    pub(crate) fn new(runtime_executable: PathBuf, discovery_root: PathBuf) -> Self {
        Self {
            runtime_executable,
            discovery_root,
            started: Arc::default(),
        }
    }

    pub(crate) fn started_hosts(&self) -> &Arc<started_hosts::StartedHosts> {
        &self.started
    }

    fn launch_with_environment(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: ProviderStateEnvironment,
        presentation_predecessor: Option<PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        let runtime_executable = self.runtime_executable.clone();
        let discovery_root = self.discovery_root.clone();
        let started = Arc::clone(&self.started);
        Box::pin(async move {
            request
                .validate()
                .map_err(|_| rejected_failure("workflow_launch_invalid"))?;
            if request.runtime_kind_id.as_str() != "runtime.hmux" {
                return Err(rejected_failure("workflow_runtime_unsupported"));
            }
            let runtime = if request.initial_prompt.is_some()
                && dure_provider_adapter::ManagedInput::for_provider(request.provider_id.as_str())
                    .is_some()
            {
                crate::hmux_build_info::read(&runtime_executable).await
            } else {
                None
            };
            tokio::task::spawn_blocking(move || {
                let managed = managed_create::prepare(
                    &request,
                    provider_state_environment,
                    presentation_predecessor,
                    runtime.as_ref(),
                )?;
                let resolution = ManagedSessionCreator::new(&runtime_executable)
                    .with_discovery_root(&discovery_root)
                    .create_or_reconcile_and_advance(managed);
                match resolution {
                    Ok(
                        ManagedCreateAdvanceResolution::Current(created)
                        | ManagedCreateAdvanceResolution::Advanced(created),
                    ) => {
                        let descriptor = created.session().descriptor();
                        let session = WorkflowSessionGenerationV1 {
                            session_id: descriptor.session_id.clone(),
                            workspace_id: descriptor.workspace_id.clone(),
                            provider_id: request.provider_id,
                            runner_principal: descriptor.runner_principal.clone(),
                            runner_instance: descriptor.runner_instance.clone(),
                            channel_epoch: descriptor.channel_epoch.clone(),
                            host_instance_id: descriptor.host_instance_id.clone(),
                            terminal_epoch: descriptor.terminal_epoch.clone(),
                        };
                        // Only a Host the runtime started now, never one a
                        // ledger names.
                        if let Some(host) = created.spawned_host() {
                            let generation = started_hosts::Generation::of(&session);
                            started.started(generation, host.clone());
                        }
                        Ok(WorkflowSessionLaunchReceiptV1 {
                            launch_idempotency_key: created.receipt().idempotency_key().to_owned(),
                            session,
                        })
                    }
                    Ok(ManagedCreateAdvanceResolution::Pending) => {
                        Err(failure(MANAGED_CREATE_PENDING_CODE))
                    }
                    Ok(ManagedCreateAdvanceResolution::AuthorityUnavailable(authority)) => {
                        Err(failure(&authority.code))
                    }
                    Err(error) => Err(match error.disposition() {
                        ManagedCreateFailureDisposition::Rejected => rejected_failure(error.code()),
                        ManagedCreateFailureDisposition::Retryable => failure(error.code()),
                    }
                    .with_detail(crate::workspace_git::bounded_detail(&error.to_string()))),
                }
            })
            .await
            .map_err(|_| failure("workflow_launch_worker_failed"))?
        })
    }
}

impl CredentialAwareWorkflowSessionLauncher for HmuxWorkflowSessionLauncher {
    fn launch_with_provider_state(
        &self,
        request: WorkflowSessionLaunchRequestV1,
        provider_state_environment: ProviderStateEnvironment,
        presentation_predecessor: Option<PresentationCheckpointPredecessor>,
    ) -> WorkflowSessionLaunchFutureV1 {
        self.launch_with_environment(
            request,
            provider_state_environment,
            presentation_predecessor,
        )
    }

    fn give_started_host(&self, agent: &str, session: &WorkflowSessionGenerationV1) {
        self.started
            .give(agent, &started_hosts::Generation::of(session));
    }

    fn started_host(
        &self,
        agent: &str,
        generation: &started_hosts::Generation,
    ) -> Option<ProcessDescriptor> {
        self.started.of(agent, generation)
    }

    fn agent_of_host(&self, host: &ProcessDescriptor) -> Option<dure_app::AgentIdV1> {
        self.started.agent_of(host)
    }

    fn started_hosts_to_carry(&self) -> Vec<started_hosts::Carried> {
        self.started.to_carry()
    }

    fn take_carried_hosts(&self, carried: Vec<started_hosts::Carried>) -> usize {
        self.started.take_carried(carried)
    }

    fn report_startup_gate(
        &self,
        session: WorkflowSessionGenerationV1,
        _gate: AgentSpawnStartupGateKindV1,
    ) -> StartupGateReportFuture<'_> {
        let runtime_executable = self.runtime_executable.clone();
        let discovery_root = self.discovery_root.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let fence = workflow_session_fence(&session).map_err(|failure| failure.code)?;
                let request = hmux_client::ManagedAttachRequest::new(
                    &session.session_id,
                    &session.workspace_id,
                )
                .map_err(|error| error.to_string())?;
                let cwd = std::env::current_dir()
                    .map_err(|_| "startup_gate_report_cwd_unavailable".to_string())?;
                // The fence pins the report to the generation this launch
                // created, so a successor Host never inherits the gate. It is
                // reported once, and only this launch's own receipt waits for
                // it, so a late Host gets its time.
                let outcome = hmux_client::ManagedAgentStateReporter::new(
                    runtime_executable,
                    cwd,
                    hmux_client::ReportWait::Patient,
                )
                .with_discovery_root(discovery_root)
                .report_agent_state_for_fence(request, startup_gate_report(), fence)
                .map_err(|error| error.code().to_string())?;
                match outcome {
                    hmux_client::AgentStateReportOutcome::Applied
                    | hmux_client::AgentStateReportOutcome::NoOp => Ok(()),
                    hmux_client::AgentStateReportOutcome::DroppedExited => {
                        Err("startup_gate_report_provider_exited".to_string())
                    }
                }
            })
            .await
            .map_err(|_| "startup_gate_report_worker_failed".to_string())?
        })
    }

    fn observe_launch_prompt(
        &self,
        session: WorkflowSessionGenerationV1,
        watch: LaunchPromptWatch,
    ) -> LaunchPromptObservationFuture<'_> {
        let discovery_root = self.discovery_root.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                observe_launch_prompt(
                    &discovery_root,
                    &session,
                    LAUNCH_PROMPT_OBSERVATION_TIMEOUT,
                    watch,
                )
            })
            .await
            .ok()
            .flatten()
        })
    }

    fn follow_first_prompt(&self, session: WorkflowSessionGenerationV1) -> FirstPromptFuture<'_> {
        Box::pin(follow_first_prompt(self.discovery_root.clone(), session))
    }
}

/// How often a Host that can't be watched is tried again before its prompt's
/// end counts as unknown, and how long apart.
const FIRST_PROMPT_TRIES: usize = 5;
const FIRST_PROMPT_RETRY: Duration = Duration::from_secs(2);

/// One connection's part of the watch on a held first prompt.
enum FirstPromptWatched {
    Answered(FirstPrompt),
    /// The session has exited: its Host answers no more.
    HostStopped,
    /// The connection ended, or never stood.
    Lost,
}

/// Ends the watch when nobody waits for it any more.
struct EndWatch(Option<hmux_client::ObserverInterrupt>);

impl Drop for EndWatch {
    fn drop(&mut self) {
        if let Some(interrupt) = self.0.take() {
            interrupt.interrupt();
        }
    }
}

/// Watches the Host's agent state, which carries what became of the prompt,
/// also of an agent that has just exited, which the Host says before it stops.
async fn follow_first_prompt(
    discovery_root: PathBuf,
    session: WorkflowSessionGenerationV1,
) -> FirstPrompt {
    for attempt in 0..FIRST_PROMPT_TRIES {
        if attempt > 0 {
            tokio::time::sleep(FIRST_PROMPT_RETRY).await;
        }
        let (root, session) = (discovery_root.clone(), session.clone());
        let connected = tokio::task::spawn_blocking(move || {
            let observer = connect_observer(&root, &session)?;
            let interrupt = observer.interrupt_handle().ok()?;
            Some((observer, interrupt, session))
        })
        .await;
        let Ok(Some((observer, interrupt, session))) = connected else {
            continue;
        };
        let _end = EndWatch(Some(interrupt));
        // Not a runtime worker: a person may take hours to sign in, and the
        // backend must be able to stop meanwhile.
        let (answered, answer) = tokio::sync::oneshot::channel();
        thread::spawn(move || {
            let _ = answered.send(watch_first_prompt(observer, &session));
        });
        match answer.await {
            Ok(FirstPromptWatched::Answered(answer)) => return answer,
            Ok(FirstPromptWatched::HostStopped) => return FirstPrompt::Unknown,
            Ok(FirstPromptWatched::Lost) | Err(_) => {}
        }
    }
    FirstPrompt::Unknown
}

fn connect_observer(
    discovery_root: &std::path::Path,
    session: &WorkflowSessionGenerationV1,
) -> Option<LocalSessionObserver> {
    LocalSessionObserver::connect(
        &LocalSessionCatalog::new(discovery_root),
        &SessionSelector::new(&session.session_id, Some(session.workspace_id.clone())),
        ObserverAttachOptions::default(),
    )
    .ok()
}

/// What `state` settles of a prompt held in `terminal_epoch`, or `None` while
/// the Host still holds it.
fn first_prompt_step(
    state: &hmux_client::AgentRuntimeStateDescriptor,
    terminal_epoch: &str,
) -> Option<FirstPromptWatched> {
    if state.terminal_epoch != terminal_epoch {
        return Some(FirstPromptWatched::HostStopped);
    }
    let answer = FirstPrompt::of(state.fresh_prompt.as_ref());
    (answer != FirstPrompt::Held).then_some(FirstPromptWatched::Answered(answer))
}

fn watch_first_prompt(
    mut observer: LocalSessionObserver,
    session: &WorkflowSessionGenerationV1,
) -> FirstPromptWatched {
    let attachment = observer.attachment();
    let mut watched = if exact_observer_matches(attachment, session) {
        attachment
            .initial_snapshot
            .agent_runtime_state
            .as_deref()
            .and_then(|state| first_prompt_step(state, &session.terminal_epoch))
    } else {
        Some(FirstPromptWatched::HostStopped)
    };
    while watched.is_none() {
        watched = match observer.read_event() {
            Ok(Some(ObserverEvent::AgentRuntimeState(state))) => {
                first_prompt_step(&state, &session.terminal_epoch)
            }
            Ok(Some(ObserverEvent::Exit(_))) => Some(FirstPromptWatched::HostStopped),
            // Agent state frames are whole states: nothing else matters here.
            Ok(Some(_)) => None,
            Ok(None) | Err(_) => Some(FirstPromptWatched::Lost),
        };
    }
    let _ = observer.detach();
    watched.unwrap_or(FirstPromptWatched::Lost)
}

/// Watch the exact session generation until its agent state settles what
/// became of the launch prompt, or the timeout passes. Every failure to
/// observe ends in `None`, unless the provider had already started a turn the
/// watch was only waiting to see refused: the Hub then claims nothing it did
/// not see.
fn observe_launch_prompt(
    discovery_root: &std::path::Path,
    session: &WorkflowSessionGenerationV1,
    timeout: Duration,
    watch: LaunchPromptWatch,
) -> Option<LaunchPromptObservation> {
    let catalog = LocalSessionCatalog::new(discovery_root);
    let selector = SessionSelector::new(&session.session_id, Some(session.workspace_id.clone()));
    let mut deadline = std::time::Instant::now() + timeout;
    if let LaunchPromptWatch::StartWaitWithin(within) = watch {
        deadline = deadline.min(std::time::Instant::now() + within);
    }
    let mut observer = LocalSessionObserver::connect(
        &catalog,
        &selector,
        ObserverAttachOptions::default()
            .with_handshake_timeout(timeout)
            .with_handshake_completion_timeout(timeout)
            .with_handshake_deadline(deadline),
    )
    .ok()?;
    let initial = observer
        .attachment()
        .initial_snapshot
        .agent_runtime_state
        .as_deref()
        .map(|state| launch_prompt_step(state, &session.terminal_epoch, watch));
    let mut turn_started = false;
    match initial {
        _ if !exact_observer_matches(observer.attachment(), session) => {
            let _ = observer.detach();
            return None;
        }
        Some(LaunchPromptStep::Settled(observation)) => {
            let _ = observer.detach();
            return observation;
        }
        Some(LaunchPromptStep::TurnStarted { unrefused_for }) => {
            turn_started = true;
            deadline = deadline.min(std::time::Instant::now() + unrefused_for);
        }
        Some(LaunchPromptStep::Pending) | None => {}
    }
    // A turn that stood until the watch ended was not refused.
    let unrefused = |turn_started: bool| turn_started.then_some(LaunchPromptObservation::TakenUp);
    let Ok(interrupt) = observer.interrupt_handle() else {
        let _ = observer.detach();
        return unrefused(turn_started);
    };
    // The watchdog interrupts the read at the deadline; a turn start can only
    // bring that deadline closer. Dropping the sender cancels it.
    let (shorten_watch, watch_shortened) = mpsc::channel::<std::time::Instant>();
    let watchdog = thread::spawn(move || {
        let mut deadline = deadline;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            match watch_shortened.recv_timeout(remaining) {
                Ok(earlier) => deadline = deadline.min(earlier),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    interrupt.interrupt();
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    let observation = loop {
        match observer.read_event() {
            Ok(Some(ObserverEvent::AgentRuntimeState(state))) => {
                match launch_prompt_step(&state, &session.terminal_epoch, watch) {
                    LaunchPromptStep::Pending => {}
                    LaunchPromptStep::TurnStarted { unrefused_for } => {
                        if !turn_started {
                            turn_started = true;
                            let _ = shorten_watch.send(std::time::Instant::now() + unrefused_for);
                        }
                    }
                    LaunchPromptStep::Settled(observation) => break observation,
                }
            }
            // Agent state frames are whole states, so a missed output range
            // loses nothing this watch reads.
            Ok(Some(
                ObserverEvent::Output(_)
                | ObserverEvent::Snapshot(_)
                | ObserverEvent::ProviderConversationIdentity(_)
                | ObserverEvent::ReplayGap(_),
            )) => {}
            Ok(Some(ObserverEvent::Exit(_))) => break None,
            Ok(None) | Err(_) => break unrefused(turn_started),
        }
    };
    drop(shorten_watch);
    let _ = watchdog.join();
    let _ = observer.detach();
    observation
}

enum LaunchPromptState {
    Pending,
    /// The provider is working on its first turn and has not finished one.
    TurnStarted,
    Settled(LaunchPromptObservation),
    /// The provider exited or the session moved on to another terminal.
    Gone,
}

/// A provider that already finished a turn took the launch prompt up; one
/// working on its first turn started on it. One asking for input before its
/// first turn is stopped ahead of it. Anything else, such as the waiting state
/// of a provider that is still starting or a dialog its program shows that
/// the provider never asked about, is not evidence yet.
fn launch_prompt_state(
    state: &hmux_client::AgentRuntimeStateDescriptor,
    terminal_epoch: &str,
) -> LaunchPromptState {
    if state.terminal_epoch != terminal_epoch
        || state.lifecycle == hmux_client::AgentRuntimeLifecycle::Exited
    {
        return LaunchPromptState::Gone;
    }
    let turn_completed = state
        .turn_completed_count
        .parse::<u64>()
        .is_ok_and(|count| count > 0);
    // Only an agent at work on the prompt asks a question of its own.
    if turn_completed || state.question_request.is_some() {
        LaunchPromptState::Settled(LaunchPromptObservation::TakenUp)
    } else if state.activity == hmux_client::AgentRuntimeActivity::Working {
        LaunchPromptState::TurnStarted
    } else if state.attention == hmux_client::AgentRuntimeAttention::InputRequired
        && state.input_reason == Some(hmux_client::AgentInputReason::FirstRunPrompt)
    {
        LaunchPromptState::Settled(LaunchPromptObservation::FirstRunPrompt)
    } else if state.attention == hmux_client::AgentRuntimeAttention::InputRequired
        && state.input_reason == Some(hmux_client::AgentInputReason::StartHeld)
    {
        LaunchPromptState::Settled(LaunchPromptObservation::StartHeld)
    } else if state.attention == hmux_client::AgentRuntimeAttention::InputRequired
        // A wait the Host raises itself (a dialog in the terminal, prompts
        // unsent text holds) is no sign-in gate. A reason this build does not
        // know reads as a plain input wait.
        && state
            .input_reason
            .is_none_or(|reason| reason == hmux_client::AgentInputReason::Unknown)
    {
        LaunchPromptState::Settled(LaunchPromptObservation::InputRequired(state.startup_gate))
    } else {
        LaunchPromptState::Pending
    }
}

/// What one agent state does to a watch.
#[derive(Debug, Eq, PartialEq)]
enum LaunchPromptStep {
    Pending,
    /// The first turn started but its provider may still refuse it; watch at
    /// most this much longer.
    TurnStarted {
        unrefused_for: Duration,
    },
    Settled(Option<LaunchPromptObservation>),
}

fn launch_prompt_step(
    state: &hmux_client::AgentRuntimeStateDescriptor,
    terminal_epoch: &str,
    watch: LaunchPromptWatch,
) -> LaunchPromptStep {
    match (launch_prompt_state(state, terminal_epoch), watch) {
        (LaunchPromptState::Pending, _) => LaunchPromptStep::Pending,
        (LaunchPromptState::TurnStarted, LaunchPromptWatch::StartWaitWithin(_)) => {
            LaunchPromptStep::Settled(None)
        }
        (LaunchPromptState::TurnStarted, LaunchPromptWatch::TurnStart) => {
            LaunchPromptStep::Settled(Some(LaunchPromptObservation::TakenUp))
        }
        (LaunchPromptState::TurnStarted, LaunchPromptWatch::TurnStartUnrefusedFor(window)) => {
            LaunchPromptStep::TurnStarted {
                unrefused_for: window,
            }
        }
        (LaunchPromptState::Settled(observation), _) => {
            LaunchPromptStep::Settled(Some(observation))
        }
        (LaunchPromptState::Gone, _) => LaunchPromptStep::Settled(None),
    }
}

#[cfg(test)]
mod launch_prompt_tests {
    use super::*;
    use hmux_client::{
        AgentRuntimeActivity as Activity, AgentRuntimeAttention as Attention,
        AgentRuntimeLifecycle as Lifecycle, AgentRuntimeStateDescriptor,
    };

    fn state(
        lifecycle: Lifecycle,
        activity: Activity,
        attention: Attention,
        turns: &str,
    ) -> AgentRuntimeStateDescriptor {
        AgentRuntimeStateDescriptor {
            approval_request: None,
            question_request: None,
            progress: None,
            terminal_epoch: "terminal-1".into(),
            revision: "2".into(),
            observed_through_output_seq: "40".into(),
            lifecycle,
            activity,
            attention,
            attention_since_unix_ms: None,
            compacting_since_unix_ms: None,
            attention_id: (attention != Attention::None).then(|| "attention-1".into()),
            source: hmux_client::AgentRuntimeStateSource::ProviderEvent,
            turn_completed_count: turns.into(),
            last_turn_by_person: false,
            program_status: None,
            background_work: false,
            scheduled_only: false,
            held_prompts: None,
            turn_failure: None,
            startup_gate: None,
            input_reason: None,
            fresh_prompt: None,
            limit_menu_since_unix_ms: None,
        }
    }

    fn read(state: &AgentRuntimeStateDescriptor) -> Option<Option<LaunchPromptObservation>> {
        match launch_prompt_step(state, "terminal-1", LaunchPromptWatch::TurnStart) {
            LaunchPromptStep::Pending => None,
            LaunchPromptStep::TurnStarted { .. } => {
                unreachable!("a turn start settles a Codex watch")
            }
            LaunchPromptStep::Settled(observation) => Some(observation),
        }
    }

    #[test]
    fn a_held_prompt_is_followed_until_its_own_start_says_what_became_of_it() {
        use hmux_session_protocol::{FreshPromptLetGoReason, FreshPromptProjection};

        let step = |said: Option<FreshPromptProjection>, terminal_epoch: &str| {
            let mut state = state(Lifecycle::Running, Activity::Waiting, Attention::None, "0");
            state.fresh_prompt = said;
            first_prompt_step(&state, terminal_epoch)
        };
        let gone = FreshPromptProjection::let_go(FreshPromptLetGoReason::PersonPrompt);
        assert!(step(Some(FreshPromptProjection::HELD), "terminal-1").is_none());
        assert!(matches!(
            step(Some(FreshPromptProjection::WRITTEN), "terminal-1"),
            Some(FirstPromptWatched::Answered(FirstPrompt::Written))
        ));
        assert!(matches!(
            step(Some(gone), "terminal-1"),
            Some(FirstPromptWatched::Answered(FirstPrompt::LetGo(
                FreshPromptLetGoReason::PersonPrompt
            )))
        ));
        // An older Host never says, so there is nothing to follow.
        assert!(matches!(
            step(None, "terminal-1"),
            Some(FirstPromptWatched::Answered(FirstPrompt::NotSaid))
        ));
        // The next start's word is not this one's.
        assert!(matches!(
            step(Some(gone), "terminal-0"),
            Some(FirstPromptWatched::HostStopped)
        ));
    }

    /// Codex's driver names its sign-in screen and not its question about
    /// hooks, which is how a launch tells them apart.
    #[test]
    fn input_before_any_turn_keeps_the_gate_the_provider_names() {
        let mut signed_out = state(
            Lifecycle::Running,
            Activity::Waiting,
            Attention::InputRequired,
            "0",
        );
        signed_out.startup_gate = Some(hmux_client::AgentStartupGate::Login);
        assert_eq!(
            read(&signed_out),
            Some(Some(LaunchPromptObservation::InputRequired(Some(
                hmux_client::AgentStartupGate::Login
            ))))
        );
    }

    /// Claude's first act can be a question to the person. That is no missing
    /// sign-in, however soon after the prompt it comes.
    #[test]
    fn a_question_the_agent_asks_first_is_no_sign_in_gate() {
        let mut asked = state(
            Lifecycle::Running,
            Activity::Waiting,
            Attention::InputRequired,
            "0",
        );
        asked.question_request = Some(Box::new(
            serde_json::from_value(serde_json::json!({
                "questions": [{ "question": "Which database?", "options": [{ "label": "SQLite" }] }]
            }))
            .unwrap(),
        ));
        let watch = LaunchPromptWatch::TurnStartUnrefusedFor(Duration::from_secs(8));
        assert!(matches!(
            launch_prompt_step(&asked, "terminal-1", watch),
            LaunchPromptStep::Settled(Some(LaunchPromptObservation::TakenUp))
        ));
        assert_eq!(read(&asked), Some(Some(LaunchPromptObservation::TakenUp)));
    }

    #[test]
    fn a_turn_takes_the_prompt_up_and_input_before_any_turn_stops_ahead_of_it() {
        use LaunchPromptObservation::{InputRequired, TakenUp};
        for (lifecycle, activity, attention, turns, expected) in [
            // Codex's driver reports readiness before the account is read.
            (
                Lifecycle::Running,
                Activity::Waiting,
                Attention::None,
                "0",
                None,
            ),
            (
                Lifecycle::Starting,
                Activity::Waiting,
                Attention::None,
                "0",
                None,
            ),
            (
                Lifecycle::Running,
                Activity::Waiting,
                Attention::InputRequired,
                "0",
                Some(Some(InputRequired(None))),
            ),
            (
                Lifecycle::Running,
                Activity::Working,
                Attention::None,
                "0",
                Some(Some(TakenUp)),
            ),
            // A turn that already finished took the prompt up, whatever came next.
            (
                Lifecycle::Running,
                Activity::Waiting,
                Attention::InputRequired,
                "1",
                Some(Some(TakenUp)),
            ),
            (
                Lifecycle::Running,
                Activity::Waiting,
                Attention::None,
                "1",
                Some(Some(TakenUp)),
            ),
            (
                Lifecycle::Exited,
                Activity::Waiting,
                Attention::None,
                "0",
                Some(None),
            ),
        ] {
            assert_eq!(
                read(&state(lifecycle, activity, attention, turns)),
                expected,
                "{lifecycle:?} {activity:?} {attention:?} turns={turns}"
            );
        }
        // The Host raised the input wait for a dialog the provider never
        // asked about: that is no sign-in gate, so the watch goes on.
        let dialog = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::TerminalDialog),
            ..state(
                Lifecycle::Running,
                Activity::Waiting,
                Attention::InputRequired,
                "0",
            )
        };
        assert_eq!(read(&dialog), None);
        // Nor is the wait for prompts the person's unsent text holds.
        let held = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::HeldPrompts),
            ..dialog.clone()
        };
        assert_eq!(read(&held), None);
        // The first-run question the launch asked for, which the Host raised
        // over a provider silent behind it, stops the watch as that question.
        let first_run = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::FirstRunPrompt),
            source: hmux_client::AgentRuntimeStateSource::ProcessLifecycle,
            ..dialog.clone()
        };
        assert_eq!(
            read(&first_run),
            Some(Some(LaunchPromptObservation::FirstRunPrompt))
        );
        // So does a silence since the start that nothing explains.
        let start_held = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::StartHeld),
            ..first_run
        };
        assert_eq!(
            read(&start_held),
            Some(Some(LaunchPromptObservation::StartHeld))
        );
        // A reason a newer Host adds is a plain input wait.
        let unknown = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::Unknown),
            ..dialog
        };
        let plain = state(
            Lifecycle::Running,
            Activity::Waiting,
            Attention::InputRequired,
            "0",
        );
        assert_eq!(read(&unknown), read(&plain));
        assert_ne!(read(&plain), None);
    }

    /// Claude Code 2.1.325 with a missing or expired login reports the
    /// prompt's turn as started (UserPromptSubmit), then ends it at sign-in
    /// (StopFailure `authentication_failed`, reported as `input_required`)
    /// instead of finishing it (Stop).
    #[test]
    fn a_refusable_turn_start_waits_for_sign_in_but_a_finished_turn_does_not() {
        use LaunchPromptObservation::{InputRequired, TakenUp};
        let window = Duration::from_secs(8);
        let step = |lifecycle, activity, attention, turns| {
            launch_prompt_step(
                &state(lifecycle, activity, attention, turns),
                "terminal-1",
                LaunchPromptWatch::TurnStartUnrefusedFor(window),
            )
        };
        // SessionStart: the provider is up and has read nothing yet.
        assert_eq!(
            step(Lifecycle::Running, Activity::Waiting, Attention::None, "0"),
            LaunchPromptStep::Pending
        );
        // UserPromptSubmit: the turn started, and may still fail at sign-in.
        assert_eq!(
            step(Lifecycle::Running, Activity::Working, Attention::None, "0"),
            LaunchPromptStep::TurnStarted {
                unrefused_for: window
            }
        );
        // StopFailure at sign-in.
        assert_eq!(
            step(
                Lifecycle::Running,
                Activity::Waiting,
                Attention::InputRequired,
                "0"
            ),
            LaunchPromptStep::Settled(Some(InputRequired(None)))
        );
        // Stop: a finished turn took the prompt up.
        for activity in [Activity::Waiting, Activity::Working] {
            assert_eq!(
                step(Lifecycle::Running, activity, Attention::None, "1"),
                LaunchPromptStep::Settled(Some(TakenUp))
            );
        }
        assert_eq!(
            step(Lifecycle::Exited, Activity::Working, Attention::None, "0"),
            LaunchPromptStep::Settled(None)
        );
    }

    /// A held brief's watch waits for the Host's own first-run wait, and a
    /// turn start shows the provider got past the question.
    #[test]
    fn a_held_briefs_watch_settles_on_the_hosts_wait_or_a_turn() {
        let step = |state: &AgentRuntimeStateDescriptor| {
            launch_prompt_step(
                state,
                "terminal-1",
                LaunchPromptWatch::StartWaitWithin(Duration::from_secs(10)),
            )
        };
        assert_eq!(
            step(&state(
                Lifecycle::Running,
                Activity::Waiting,
                Attention::None,
                "0"
            )),
            LaunchPromptStep::Pending
        );
        assert_eq!(
            step(&state(
                Lifecycle::Running,
                Activity::Working,
                Attention::None,
                "0"
            )),
            LaunchPromptStep::Settled(None)
        );
        let first_run = AgentRuntimeStateDescriptor {
            input_reason: Some(hmux_client::AgentInputReason::FirstRunPrompt),
            source: hmux_client::AgentRuntimeStateSource::ProcessLifecycle,
            ..state(
                Lifecycle::Running,
                Activity::Waiting,
                Attention::InputRequired,
                "0",
            )
        };
        assert_eq!(
            step(&first_run),
            LaunchPromptStep::Settled(Some(LaunchPromptObservation::FirstRunPrompt))
        );
    }

    #[test]
    fn another_terminal_generation_settles_nothing_about_this_launch() {
        let mut successor = state(
            Lifecycle::Running,
            Activity::Waiting,
            Attention::InputRequired,
            "0",
        );
        successor.terminal_epoch = "terminal-2".into();
        assert_eq!(read(&successor), Some(None));
    }
}

#[cfg(test)]
mod permission_tests {
    use super::managed_create::managed_launch_command;
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use dure_app::ProviderPermissionModeV1;
    use hmux_client::PermissionMode;
    use std::collections::BTreeMap;

    fn launch_request(prelaunch_command: Option<&str>) -> WorkflowSessionLaunchRequestV1 {
        WorkflowSessionLaunchRequestV1 {
            runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            launch_idempotency_key: "launch-1".into(),
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            provider_id: dure_app::ProviderIdV1::new("codex").unwrap(),
            provider_conversation_ref: None,
            permission_mode: ProviderPermissionModeV1::Default,
            provider_executable: "/opt/dure/bin/codex".into(),
            provider_arguments: Vec::new(),
            provider_resume: None,
            initial_prompt: None,
            working_directory: crate::fixture_programs::absolute("/tmp/workspace"),
            prelaunch_command: prelaunch_command
                .map(|command| dure_app::WorkflowSessionPrelaunchCommandV1::new(command).unwrap()),
            first_run_prompts: Vec::new(),
            unattended: false,
        }
    }

    #[test]
    fn claude_launch_and_resume_keep_hooks_and_use_the_same_account_project_memory() {
        use dure_app::{AgentExecutionProfileV1, WorkflowSessionResumePlanV1};
        use hmux_client::{
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostSourceRecipe,
        };
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("accounts/claude-work");
        std::fs::create_dir_all(&profile).unwrap();
        let environment = ProviderStateEnvironment::new(BTreeMap::from([(
            "CLAUDE_CONFIG_DIR".into(),
            profile.to_string_lossy().into_owned(),
        )]))
        .unwrap();
        let mut request = launch_request(None);
        request.provider_id = dure_app::ProviderIdV1::new("claude").unwrap();
        request.provider_executable = "claude".into();
        request.working_directory = root.path().to_string_lossy().into_owned();
        request.provider_arguments = vec![
            "--settings".into(),
            r#"{"hooks":{"SessionStart":[]}}"#.into(),
        ];
        request.provider_resume = WorkflowSessionResumePlanV1::from_arguments(
            Some(vec![
                "--settings".into(),
                request.provider_arguments[1].clone(),
                "--resume".into(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ]),
            &AgentExecutionProfileV1::CredentialReference {
                reference_id: "work".into(),
                credential_generation: Some("generation".into()),
            },
        );
        let managed = managed_create_request(&request, environment.clone(), None).unwrap();
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&managed.command()[2]).unwrap()).unwrap();
        let memory = std::path::Path::new(settings["autoMemoryDirectory"].as_str().unwrap());
        assert!(memory.is_dir());
        assert!(!memory.starts_with(&profile));
        assert_eq!(settings["hooks"]["SessionStart"], serde_json::json!([]));
        // Claude's brief is typed once it is ready, never carried here (#865).
        assert_eq!(managed.command().len(), 3);
        assert_eq!(managed.provider_state_environment(), &environment);
        let recipe = ManagedRehostSourceRecipe::from_create_request(&managed)
            .unwrap()
            .unwrap();
        let resume = recipe.rehost().render_command("conversation").unwrap();
        assert_eq!(resume[2], managed.command()[2]);
        assert_eq!(&resume[3..], &["--resume", "conversation"]);
    }

    #[test]
    fn ultracode_claude_launch_and_resume_keep_one_settings_with_hooks_and_memory() {
        use dure_app::{
            AgentExecutionProfileV1, AgentSpawnEffortSelectionV1, ProviderRuntimeIntegrationV1,
            WorkflowSessionResumePlanV1,
        };
        use hmux_client::{
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostSourceRecipe,
        };
        let root = tempfile::tempdir().unwrap();
        let control_dir = root.path().join("control");
        dure_private_files::create_private_directory(&control_dir).unwrap();
        let managed = control_dir.join("managed-claude-settings.json");
        let hooks = serde_json::json!({"SessionStart": [{"hooks": [
            {"type": "command", "command": "/fixture/managed-hook.sh"},
        ]}]});
        crate::fixture_files::write_private(
            &managed,
            serde_json::json!({ "hooks": hooks }).to_string(),
        );
        let registry = crate::provider_extension::test_integrated_provider_registry(
            "claude",
            "/fixture/claude",
            ProviderRuntimeIntegrationV1::SettingsFile {
                path: managed.to_string_lossy().into_owned(),
            },
            None,
        );
        let plan = registry
            .session_launch_plan(dure_app::AgentProviderSessionLaunchRequestV1 {
                provider_id: &dure_app::ProviderIdV1::new("claude").unwrap(),
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&AgentSpawnEffortSelectionV1::parse("ultracode").unwrap()),
                provider_conversation_ref: None,
                conversation_placeholder: MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                account_moved: false,
                launch_features: &std::collections::BTreeSet::new(),
                names_default_mode: false,
            })
            .unwrap()
            .unwrap();
        let profile = root.path().join("accounts/claude-work");
        std::fs::create_dir_all(&profile).unwrap();
        let environment = ProviderStateEnvironment::new(BTreeMap::from([(
            "CLAUDE_CONFIG_DIR".into(),
            profile.to_string_lossy().into_owned(),
        )]))
        .unwrap();
        let mut request = launch_request(None);
        request.provider_id = dure_app::ProviderIdV1::new("claude").unwrap();
        request.provider_executable = plan.launch.executable;
        request.provider_arguments = plan.launch.arguments;
        request.working_directory = root.path().to_string_lossy().into_owned();
        request.provider_resume = WorkflowSessionResumePlanV1::from_arguments(
            plan.resume_arguments,
            &AgentExecutionProfileV1::CredentialReference {
                reference_id: "work".into(),
                credential_generation: Some("generation".into()),
            },
        );

        let managed_create = managed_create_request(&request, environment, None).unwrap();
        let resume = ManagedRehostSourceRecipe::from_create_request(&managed_create)
            .unwrap()
            .unwrap()
            .rehost()
            .render_command("conversation")
            .unwrap();
        for command in [managed_create.command(), resume.as_slice()] {
            let settings: Vec<_> = command
                .iter()
                .enumerate()
                .filter(|(_, argument)| *argument == "--settings")
                .map(|(index, _)| &command[index + 1])
                .collect();
            assert_eq!(settings.len(), 1, "{command:?}");
            let document: serde_json::Value =
                serde_json::from_slice(&std::fs::read(settings[0]).unwrap()).unwrap();
            assert_eq!(document["hooks"], hooks);
            assert_eq!(document["ultracode"], true);
            assert!(
                std::path::Path::new(document["autoMemoryDirectory"].as_str().unwrap()).is_dir()
            );
            assert!(command.windows(2).any(|pair| pair == ["--effort", "xhigh"]));
        }
    }

    #[test]
    fn resume_recipe_preserves_launch_profile_without_replaying_setup_or_prompt() {
        use dure_app::{AgentExecutionProfileV1, WorkflowSessionResumePlanV1};
        use hmux_client::{
            MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostSourceRecipe,
        };

        let mut request = launch_request(Some("printf setup"));
        if cfg!(windows) {
            // A setup runs there in Dure's launcher.
            let mut launcher =
                dure_provider_adapter::managed_environment::windows_managed_launch_prefix(
                    r"C:\Dure\dure-control-plane.exe",
                    "stable",
                    None,
                );
            let program = std::mem::replace(&mut request.provider_executable, launcher.remove(0));
            launcher.push(program);
            launcher.append(&mut request.provider_arguments);
            request.provider_arguments = launcher;
        }
        request.initial_prompt = Some("initial task".into());
        request.provider_resume = WorkflowSessionResumePlanV1::from_arguments(
            Some(vec![
                "resume".into(),
                MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
            ]),
            &AgentExecutionProfileV1::CredentialReference {
                reference_id: "selected-account".into(),
                credential_generation: Some("selected-generation".into()),
            },
        );
        let environment = ProviderStateEnvironment::new(BTreeMap::from([(
            "CODEX_HOME".into(),
            crate::fixture_programs::absolute("/fixture/selected-profile"),
        )]))
        .unwrap();
        let managed = managed_create_request(&request, environment.clone(), None).unwrap();
        let mut legacy_request = request.clone();
        legacy_request.provider_resume = None;
        let legacy = managed_create_request(&legacy_request, environment.clone(), None).unwrap();
        assert_eq!(
            managed.canonical_create_identity_json().unwrap(),
            legacy.canonical_create_identity_json().unwrap(),
            "adding resume metadata must not invalidate an admitted create",
        );
        let recipe = ManagedRehostSourceRecipe::from_create_request(&managed)
            .unwrap()
            .unwrap();
        assert_eq!(
            recipe.provider_cwd().to_str(),
            Some(request.working_directory.as_str())
        );
        assert_eq!(recipe.provider_state_environment(), &environment);
        assert_eq!(recipe.rehost().launch_reference(), Some("selected-account"));
        assert_eq!(
            recipe
                .rehost()
                .render_command("learned-conversation")
                .unwrap(),
            [
                request.provider_executable.clone(),
                "resume".into(),
                "learned-conversation".into()
            ],
        );
        assert!(managed.command().contains(&"initial task".into()));
        assert!(managed.command().contains(&"printf setup".into()));

        // Every backend launch (spawn, transition, delegate) names its
        // first-run prompts on the create through this one builder, and its
        // successors keep them; they bind no create identity.
        let mut named_request = request.clone();
        named_request.first_run_prompts =
            vec![dure_app::ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap()];
        let named = managed_create_request(&named_request, environment.clone(), None).unwrap();
        assert_eq!(named.first_run_prompts(), ["experimental_code_mode"]);
        assert_eq!(
            named.canonical_create_identity_json().unwrap(),
            managed.canonical_create_identity_json().unwrap()
        );
        assert_eq!(
            ManagedRehostSourceRecipe::from_create_request(&named)
                .unwrap()
                .unwrap()
                .first_run_prompts(),
            ["experimental_code_mode"]
        );
    }

    #[test]
    fn launch_only_request_remains_launchable_without_a_rehost_recipe() {
        let managed = managed_create_request(
            &launch_request(None),
            ProviderStateEnvironment::default(),
            None,
        )
        .unwrap();
        assert!(
            hmux_client::ManagedRehostSourceRecipe::from_create_request(&managed)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn provider_permission_policy_maps_to_the_exact_hmux_mode() {
        assert_eq!(
            crate::provider_permission::to_hmux(ProviderPermissionModeV1::Default),
            PermissionMode::Default
        );
        assert_eq!(
            crate::provider_permission::to_hmux(ProviderPermissionModeV1::SkipPermissions),
            PermissionMode::BypassApprovals
        );
    }

    #[test]
    fn selected_provider_state_environment_reaches_the_private_hmux_packet() {
        let mut request = launch_request(None);
        request.provider_id = dure_app::ProviderIdV1::new("claude").unwrap();
        let environment = ProviderStateEnvironment::new(BTreeMap::from([(
            "CLAUDE_CONFIG_DIR".into(),
            crate::fixture_programs::absolute("/tmp/claude-profile"),
        )]))
        .unwrap();

        let managed = managed_create_request(&request, environment.clone(), None).unwrap();

        assert_eq!(managed.provider_state_environment(), &environment);
        assert!(!format!("{managed:?}").contains("/tmp/claude-profile"));
    }

    #[test]
    fn exact_provider_conversation_reaches_the_private_hmux_packet() {
        let mut request = launch_request(None);
        request.provider_conversation_ref = Some("conversation-1".into());

        let managed =
            managed_create_request(&request, ProviderStateEnvironment::default(), None).unwrap();

        assert_eq!(
            managed
                .conversation_identity()
                .map(ProviderConversationIdentitySeed::conversation_id),
            Some("conversation-1")
        );
        assert_eq!(
            managed.required_managed_stop_request_version(),
            Some(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION),
            "a new Native workflow must not launch a Host it cannot later stop with its exact conversation fence"
        );
    }

    #[test]
    fn presentation_predecessor_reaches_the_private_hmux_packet() {
        let predecessor = PresentationCheckpointPredecessor::new(
            "source-session",
            "source-runner",
            "source-instance",
            7,
            "source-host",
            "source-terminal",
        )
        .unwrap();

        let managed = managed_create_request(
            &launch_request(None),
            ProviderStateEnvironment::default(),
            Some(predecessor.clone()),
        )
        .unwrap();

        assert_eq!(managed.presentation_predecessor(), Some(&predecessor));
    }

    #[cfg(unix)]
    #[test]
    fn setup_runs_before_the_provider_in_the_same_managed_session() {
        assert_eq!(
            managed_launch_command(
                &launch_request(Some("pnpm install && printf '%s' done")),
                None
            )
            .unwrap(),
            vec![
                "/bin/sh",
                "-c",
                "set -e; /bin/sh -c \"$1\"; shift; \"$@\"; status=$?; exit \"$status\"",
                "dure-agent-setup",
                "pnpm install && printf '%s' done",
                "/opt/dure/bin/codex",
            ]
        );
    }

    #[test]
    fn dures_launcher_on_windows_runs_the_setup_itself() {
        use dure_provider_adapter::managed_environment::{
            WindowsLaunch, windows_managed_launch_prefix,
        };

        let setup = "npm ci\nprintf '%s' \"$HOME\"";
        let mut request = launch_request(Some(setup));
        let mut command = windows_managed_launch_prefix(
            r"C:\Dure\dure-control-plane.exe",
            "stable",
            Some(r"C:\Dure\bin"),
        );
        request.provider_executable = command.remove(0);
        command.push(r"C:\tools\codex.exe".into());
        request.provider_arguments = command;
        request.initial_prompt = Some("continue here".into());
        let command = managed_launch_command(&request, None).unwrap();
        let launch = WindowsLaunch::from_command(&command[0], &command[1..]).unwrap();
        assert_eq!(launch.setup, Some(setup));
        assert_eq!(launch.command_directory, Some(r"C:\Dure\bin"));
        assert_eq!(launch.program, r"C:\tools\codex.exe");
        assert_eq!(launch.arguments, ["--", "continue here"]);
    }

    #[test]
    fn a_launch_without_setup_executes_the_provider_directly() {
        assert_eq!(
            managed_launch_command(&launch_request(None), None).unwrap(),
            vec!["/opt/dure/bin/codex"]
        );
    }

    #[test]
    fn launch_prompt_is_the_final_provider_argument_with_or_without_setup() {
        // On Windows a setup needs Dure's launcher, which the test above has.
        for setup in [None, cfg!(unix).then_some("pnpm install")] {
            let mut request = launch_request(setup);
            request.provider_arguments = vec!["resume".into(), "conversation-1".into()];
            request.initial_prompt = Some("continue here".into());
            let command = managed_launch_command(&request, None).unwrap();
            assert_eq!(
                &command[command.len() - 5..],
                [
                    "/opt/dure/bin/codex",
                    "resume",
                    "conversation-1",
                    "--",
                    "continue here",
                ]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn managed_input_and_provider_launch_accept_the_same_prompt_bounds() {
        let request = managed_create_request(
            &launch_request(None),
            ProviderStateEnvironment::default(),
            None,
        )
        .unwrap();
        for text in [
            String::new(),
            "a\0b".into(),
            "é".repeat(8192),
            "x".repeat(16385),
        ] {
            assert_eq!(
                dure_app::agent_provider_launch_prompt_is_valid(&text),
                request.clone().with_private_input(text).is_ok(),
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_stdin_is_negotiated_before_fresh_or_resumed_create() {
        let marker = "first line\n--literal $HOME";
        let old = serde_json::from_str(r#"{"capabilities":["managed_create_v6"]}"#).unwrap();
        let unknown = serde_json::from_str(r#"{"error":"unavailable"}"#).unwrap();
        let capable = serde_json::from_value(serde_json::json!({"capabilities": [
            hmux_runtime_contract::MANAGED_CREATE_CAPABILITY,
            hmux_runtime_contract::MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY
        ]}))
        .unwrap();
        for setup in [None, Some("true")] {
            let mut request = launch_request(setup);
            request.provider_id = dure_app::ProviderIdV1::new("openclaude").unwrap();
            request.provider_executable = "/fixture/launcher".into();
            request.provider_arguments = vec!["/fixture/provider".into()];
            request.initial_prompt = Some(marker.into());
            for conversation in [None, Some("exact")] {
                if let Some(id) = conversation {
                    request.provider_conversation_ref = Some(id.into());
                    request
                        .provider_arguments
                        .extend(["--resume".into(), id.into()]);
                }
                let prepare = |info| {
                    managed_create::prepare(
                        &request,
                        ProviderStateEnvironment::default(),
                        None,
                        info,
                    )
                };
                assert!(prepare(None).is_err());
                assert!(prepare(Some(&unknown)).is_err());
                let legacy = prepare(Some(&old)).unwrap();
                assert!(legacy.private_input().is_none());
                assert_eq!(legacy.command().last().unwrap(), &format!("\n{marker}"));
                let negotiated = prepare(Some(&capable)).unwrap();
                assert_eq!(
                    negotiated.private_input().unwrap().as_bytes(),
                    marker.as_bytes()
                );
                assert!(negotiated.command().ends_with(&request.provider_arguments));
                assert!(negotiated.command().iter().all(|arg| !arg.contains(marker)));
                assert!(negotiated.command().iter().any(|arg| arg.contains("<&3")));
                if setup.is_some() {
                    assert!(negotiated.command()[2].contains("3<&-"));
                }
            }
        }
    }

    #[test]
    fn file_input_requires_a_reopenable_descriptor_for_fresh_and_exact_launches() {
        use hmux_runtime_contract::{
            MANAGED_CREATE_CAPABILITY, MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
            MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
        };
        let prompt = "--literal $HOME\nsecond line";
        // On Windows a setup needs Dure's launcher.
        let setups: &[_] = if cfg!(windows) {
            &[None]
        } else {
            &[None, Some("true")]
        };
        for &setup in setups {
            let mut request = launch_request(setup);
            request.provider_id = dure_app::ProviderIdV1::new("goose").unwrap();
            request.provider_executable = crate::fixture_programs::absolute("/fixture/goose");
            request.provider_arguments = ["run", "--interactive", "--text=", "--model", "fixture"]
                .map(String::from)
                .into();
            request.initial_prompt = Some(prompt.into());
            for conversation in [None, Some("exact")] {
                if let Some(id) = conversation {
                    request.provider_conversation_ref = Some(id.into());
                    request.provider_arguments.extend([
                        "--resume".into(),
                        "--session-id".into(),
                        id.into(),
                    ]);
                }
                let prepare = |capability| {
                    let info = serde_json::from_value(serde_json::json!({"capabilities": [
                        MANAGED_CREATE_CAPABILITY, capability
                    ]}))
                    .unwrap();
                    managed_create::prepare(
                        &request,
                        ProviderStateEnvironment::default(),
                        None,
                        Some(&info),
                    )
                };
                if dure_provider_adapter::provider_shutdown_message(request.provider_id.as_str())
                    .is_some()
                {
                    for capability in [
                        MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY,
                        MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY,
                    ] {
                        assert_eq!(
                            prepare(capability).err().unwrap().code,
                            "initial_prompt_launch_unsupported"
                        );
                    }
                    continue;
                }
                let legacy = prepare(MANAGED_CREATE_PRIVATE_INPUT_CAPABILITY).unwrap();
                assert!(legacy.private_input().is_none());
                assert!(legacy.command().contains(&format!("--text={prompt}")));
                // Hmux takes no private input on Windows, and never lists it there.
                if cfg!(windows) {
                    continue;
                }
                let file = prepare(MANAGED_CREATE_PRIVATE_INPUT_FILE_CAPABILITY).unwrap();
                assert_eq!(file.private_input().unwrap().as_bytes(), prompt.as_bytes());
                let mut expected = vec![
                    request.provider_executable.as_str(),
                    "run",
                    "--interactive",
                    "--instructions",
                    "/dev/fd/3",
                    "--model",
                    "fixture",
                ];
                if let Some(id) = conversation {
                    expected.extend(["--resume", "--session-id", id]);
                }
                assert_eq!(
                    &file.command()[file.command().len() - expected.len()..],
                    expected
                );
                assert!(file.command().iter().all(|arg| !arg.contains(prompt)));
                if setup.is_some() {
                    assert!(file.command()[2].contains("3<&-"));
                }
            }
        }
    }

    #[test]
    fn a_deferred_gemini_brief_waits_for_the_editor() {
        let registry = crate::provider_extension::test_local_agent_provider_registry();
        let gemini = dure_app::ProviderIdV1::new("gemini").unwrap();
        assert_eq!(
            first_prompt_target(&registry, &gemini),
            AgentProviderPromptTargetV1::ProviderEvent
        );
        let codex = dure_app::ProviderIdV1::new("codex").unwrap();
        assert_eq!(
            first_prompt_target(&registry, &codex),
            AgentProviderPromptTargetV1::LaunchArgument
        );
    }

    #[test]
    fn opencode_launch_uses_the_named_prompt_without_replacing_prepared_settings() {
        let mut request = launch_request(None);
        request.provider_id = dure_app::ProviderIdV1::new("opencode").unwrap();
        request.provider_executable = "/opt/dure/bin/opencode".into();
        request.provider_arguments =
            vec!["--model".into(), "fixture/model".into(), "--auto".into()];
        request.initial_prompt = Some("한글 입력\ncontinue here".into());
        assert_eq!(
            managed_launch_command(&request, None).unwrap(),
            vec![
                "/opt/dure/bin/opencode",
                "--model",
                "fixture/model",
                "--auto",
                "--prompt",
                "한글 입력\ncontinue here",
            ]
        );
        request.provider_conversation_ref = Some("ses_exact_fixture".into());
        assert!(managed_launch_command(&request, None).is_err());
    }

    #[test]
    fn completion_adapter_and_skip_permissions_reach_the_actual_codex_argv() {
        use std::fs;
        use std::process::Command;

        let fixture = tempfile::tempdir().unwrap();
        let provider = fixture.path().join("codex-capture");
        let capture = fixture.path().join("argv.txt");
        write_fixture_executable(
            &provider,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$DURE_PROVIDER_ARGV_CAPTURE\"\n",
        );

        let mut request = launch_request(None);
        request.permission_mode = ProviderPermissionModeV1::SkipPermissions;
        request.provider_arguments =
            crate::provider_extension::test_local_agent_provider_registry()
                .launch_plan(
                    &request.provider_id,
                    &request.permission_mode,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap()
                .arguments;
        request.provider_executable = provider.to_string_lossy().into_owned();
        let command = managed_launch_command(&request, None).unwrap();
        let status = Command::new(&command[0])
            .args(&command[1..])
            .env("DURE_PROVIDER_ARGV_CAPTURE", &capture)
            .status()
            .unwrap();

        assert!(status.success());
        let expected = format!(
            "{}\n",
            crate::provider_extension::test_codex_provider_arguments(
                ProviderPermissionModeV1::SkipPermissions,
            )
            .join("\n")
        );
        assert_eq!(fs::read_to_string(capture).unwrap(), expected);
    }

    // On Windows Dure's launcher runs the setup (`tests/managed_launch.rs`).
    #[cfg(unix)]
    #[test]
    fn setup_failure_prevents_provider_launch_and_success_preserves_output_order() {
        let mut successful = launch_request(Some("printf 'setup\\n'"));
        successful.provider_executable = "/bin/echo".into();
        let command = managed_launch_command(&successful, None).unwrap();
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"setup\n\n");

        let mut failed = launch_request(Some("printf 'setup failed\\n'; exit 7"));
        failed.provider_executable = "/bin/echo".into();
        let command = managed_launch_command(&failed, None).unwrap();
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"setup failed\n");
    }
}

#[derive(Clone)]
pub(crate) struct HmuxWorkflowPromptDeliverer {
    discovery_root: PathBuf,
    agent_providers: Arc<AgentProviderRegistry>,
}

impl HmuxWorkflowPromptDeliverer {
    pub(crate) fn new(
        discovery_root: PathBuf,
        agent_providers: Arc<AgentProviderRegistry>,
    ) -> Self {
        Self {
            discovery_root,
            agent_providers,
        }
    }
}

impl WorkflowPromptDeliverer for HmuxWorkflowPromptDeliverer {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        let discovery_root = self.discovery_root.clone();
        let agent_providers = Arc::clone(&self.agent_providers);
        Box::pin(async move {
            request
                .validate()
                .map_err(|_| prompt_failure("workflow_prompt_delivery_invalid", false))?;
            if request.runtime_kind_id.as_str() != "runtime.hmux" {
                return Err(prompt_failure("workflow_runtime_unsupported", false));
            }
            tokio::task::spawn_blocking(move || {
                deliver_agent_prompt(&discovery_root, &agent_providers, &request)
            })
            .await
            .map_err(|_| prompt_failure("workflow_prompt_delivery_worker_failed", true))?
        })
    }

    fn dismiss_limit_menu(
        &self,
        session: WorkflowSessionGenerationV1,
    ) -> dure_app::WorkflowLimitMenuDismissFutureV1 {
        let discovery_root = self.discovery_root.clone();
        Box::pin(async move {
            let fence = workflow_session_fence(&session).map_err(|error| error.code)?;
            tokio::task::spawn_blocking(move || {
                let catalog = LocalSessionCatalog::new(&discovery_root);
                match hmux_client::dismiss_local_limit_menu(
                    &catalog,
                    &fence,
                    Duration::from_secs(5),
                    Duration::from_secs(2),
                ) {
                    Ok(hmux_client::LimitMenuDismissOutcome::Closed) => {
                        Ok(dure_app::WorkflowLimitMenuDismissOutcomeV1::Closed)
                    }
                    Ok(hmux_client::LimitMenuDismissOutcome::EscapeWritten) => {
                        Ok(dure_app::WorkflowLimitMenuDismissOutcomeV1::EscapeWritten)
                    }
                    Ok(hmux_client::LimitMenuDismissOutcome::Refused(reason)) => {
                        Ok(dure_app::WorkflowLimitMenuDismissOutcomeV1::Refused {
                            person_active: reason
                                == hmux_client::DismissLimitMenuRefusal::PersonActive,
                        })
                    }
                    Ok(hmux_client::LimitMenuDismissOutcome::Unsupported) => {
                        Ok(dure_app::WorkflowLimitMenuDismissOutcomeV1::Unsupported)
                    }
                    Err(error) => Err(error.code().to_owned()),
                }
            })
            .await
            .map_err(|_| "workflow_limit_menu_dismiss_worker_failed".to_owned())?
        })
    }
}

#[derive(Clone)]
pub(crate) struct HmuxWorkflowPromptActivityObserver {
    discovery_root: PathBuf,
}

impl HmuxWorkflowPromptActivityObserver {
    pub(crate) fn new(discovery_root: PathBuf) -> Self {
        Self { discovery_root }
    }
}

impl WorkflowPromptActivityObserver for HmuxWorkflowPromptActivityObserver {
    fn observe(
        &self,
        request: WorkflowPromptActivityObservationRequestV1,
    ) -> WorkflowPromptActivityFutureV1 {
        let discovery_root = self.discovery_root.clone();
        Box::pin(async move {
            let baseline = request.input_baseline_output_sequence.clone();
            request
                .validate()
                .map_err(|_| activity_failure("workflow_prompt_activity_invalid", &baseline))?;
            if request.runtime_kind_id.as_str() != "runtime.hmux" {
                return Err(activity_failure("workflow_runtime_unsupported", &baseline));
            }
            let worker_baseline = baseline.clone();
            tokio::task::spawn_blocking(move || {
                let catalog = LocalSessionCatalog::new(discovery_root);
                let selector = SessionSelector::new(
                    &request.session.session_id,
                    Some(request.session.workspace_id.clone()),
                );
                let deadline = std::time::Instant::now() + PROMPT_ACTIVITY_TIMEOUT;
                let mut observer = LocalSessionObserver::connect(
                    &catalog,
                    &selector,
                    ObserverAttachOptions::default()
                        .with_handshake_timeout(PROMPT_ACTIVITY_TIMEOUT)
                        .with_handshake_completion_timeout(PROMPT_ACTIVITY_TIMEOUT)
                        .with_handshake_deadline(deadline),
                )
                .map_err(|error| activity_failure(error.code(), &worker_baseline))?;
                if !exact_observer_matches(observer.attachment(), &request.session) {
                    let _ = observer.detach();
                    return Err(activity_failure(
                        "workflow_prompt_session_stale",
                        &worker_baseline,
                    ));
                }

                let baseline_value = parse_output_seq(&worker_baseline, &worker_baseline)?;
                let initial = &observer.attachment().initial_snapshot;
                if initial.terminal_epoch != request.session.terminal_epoch {
                    let _ = observer.detach();
                    return Err(activity_failure(
                        "workflow_prompt_state_stale",
                        &worker_baseline,
                    ));
                }
                let initial_output_seq = initial.sequence_through.clone();
                let initial_value = parse_output_seq(&initial_output_seq, &worker_baseline)?;
                if initial_value < baseline_value {
                    let _ = observer.detach();
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &initial_output_seq,
                    ));
                }
                if initial_value > baseline_value {
                    let observed = activity_observed(&initial_output_seq);
                    let _ = observer.detach();
                    return Ok(observed);
                }

                let interrupt = observer
                    .interrupt_handle()
                    .map_err(|error| activity_failure(error.code(), &initial_output_seq))?;
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    let stalled = activity_stalled(&initial_output_seq);
                    let _ = observer.detach();
                    return Ok(stalled);
                }
                let timed_out = Arc::new(AtomicBool::new(false));
                let watchdog_timeout = Arc::clone(&timed_out);
                let (cancel_watchdog, watchdog_cancelled) = mpsc::channel();
                let watchdog = thread::spawn(move || {
                    if watchdog_cancelled.recv_timeout(remaining).is_err() {
                        watchdog_timeout.store(true, Ordering::Release);
                        interrupt.interrupt();
                    }
                });
                let result = wait_for_prompt_activity(
                    &mut observer,
                    &request.session.terminal_epoch,
                    baseline_value,
                    initial_output_seq,
                    &timed_out,
                );
                let _ = cancel_watchdog.send(());
                let _ = watchdog.join();
                let _ = observer.detach();
                result
            })
            .await
            .map_err(|_| activity_failure("workflow_prompt_activity_worker_failed", &baseline))?
        })
    }
}

fn first_prompt_target(
    agent_providers: &AgentProviderRegistry,
    provider: &dure_app::ProviderIdV1,
) -> AgentProviderPromptTargetV1 {
    // A brief left for the Host can belong to a resume. A provider that
    // reports its start must settle even if a fresh launch accepts an argument.
    if dure_provider_hooks::start::provider_reports_start(provider.as_str()) {
        return AgentProviderPromptTargetV1::ProviderEvent;
    }
    agent_providers
        .prompt_target(provider, None)
        .unwrap_or_default()
}

fn connect_agent_prompt(
    catalog: &LocalSessionCatalog,
    fence: &SessionFence,
) -> Result<TerminalSurfaceAttachment, WorkflowPromptDeliveryFailureV1> {
    TerminalSurfaceAttachment::connect_local_agent_prompt(catalog, fence)
        .map_err(|error| prompt_failure(error.code(), false))
}

fn deliver_agent_prompt(
    discovery_root: &std::path::Path,
    agent_providers: &AgentProviderRegistry,
    request: &WorkflowPromptDeliveryRequestV1,
) -> Result<WorkflowPromptDeliveryEvidenceV1, WorkflowPromptDeliveryFailureV1> {
    let fence = workflow_session_fence(&request.session)?;
    let catalog = LocalSessionCatalog::new(discovery_root);
    let mut surface = connect_agent_prompt(&catalog, &fence)?;
    if let WorkflowPromptDeliveryIntentV1::ExistingConversation {
        provider_conversation_id,
    } = &request.intent
    {
        surface = limit_menu::past(surface, &catalog, &fence, provider_conversation_id)?;
    }
    let brief_target = || first_prompt_target(agent_providers, &request.session.provider_id);
    let delivery = match &request.intent {
        // A brief whose agent is not ready within the wait stays with the
        // Host, which types it once the agent can take it; it is never sent
        // again, so it reads as a write that may have happened.
        WorkflowPromptDeliveryIntentV1::FreshAgent => match brief_target() {
            AgentProviderPromptTargetV1::ProviderEvent => {
                let delivered = match request.start_wait {
                    Some(start_wait) => surface.send_or_hold_fresh_agent_prompt_within(
                        request.handoff.clone(),
                        start_wait,
                        PROMPT_DELIVERY_TIMEOUT,
                    ),
                    None => surface.send_or_hold_fresh_agent_prompt_confirmed(
                        request.handoff.clone(),
                        PROMPT_DELIVERY_TIMEOUT,
                    ),
                };
                let _ = surface.detach();
                return match delivered {
                    Ok(FreshAgentPromptDelivery::Written(receipt)) => Ok(prompt_evidence(&receipt)),
                    Ok(FreshAgentPromptDelivery::Held(_)) => {
                        Err(prompt_failure(WORKFLOW_PROMPT_HELD_FOR_START, true))
                    }
                    Err(error) => Err(prompt_failure(
                        error.code(),
                        error.delivery_state() != "not_written",
                    )),
                };
            }
            AgentProviderPromptTargetV1::LaunchArgument => surface
                .send_process_observed_fresh_agent_prompt_confirmed(
                    request.handoff.clone(),
                    PROMPT_DELIVERY_TIMEOUT,
                ),
        },
        WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id,
        } => surface.send_existing_idle_agent_prompt_confirmed(
            request.handoff.clone(),
            &expected_conversation(request, provider_conversation_id)?,
            PROMPT_DELIVERY_TIMEOUT,
        ),
        // Another agent's message reaches a provider whose prompt takes typed
        // input during a turn at its next step, as the person's own prompt
        // does; the Host still refuses while a question, an approval, a
        // dialog or the person's unsent input is open.
        WorkflowPromptDeliveryIntentV1::AgentMessage {
            work_message,
            provider_conversation_id,
            limit_resets_at_ms,
            held_messages,
        } => {
            let expected = expected_conversation(request, provider_conversation_id)?;
            let queue_key = dure_provider_hooks::program_status::queued_message_key(
                request.session.provider_id.as_str(),
            )
            .filter(|_| *work_message);
            let delivery = surface
                .send_existing_agent_message_confirmed(
                    request.handoff.clone(),
                    &expected,
                    queue_key.is_some()
                        || dure_provider_adapter::native_provider_accepts_input_while_working(
                            &request.session.provider_id,
                        ),
                    limit_resets_at_ms.and_then(|resets_at_ms| u64::try_from(resets_at_ms).ok()),
                    held_messages.as_ref().map(hmux_held_messages).as_ref(),
                    PROMPT_DELIVERY_TIMEOUT,
                )
                .or_else(|refused| {
                    TerminalSurfaceAttachment::send_local_agent_prompt_before_first_report(
                        &catalog,
                        &fence,
                        &expected,
                        &request.handoff,
                        refused,
                        PROMPT_DELIVERY_TIMEOUT,
                    )
                });
            if let (Some(key), Ok(_)) = (queue_key, &delivery) {
                // Alt+M asks agy to take its queued messages at the next
                // step. A refused or unconfirmed key cannot undo the text.
                let _ = TerminalSurfaceAttachment::send_local_working_key(
                    &catalog,
                    &fence,
                    &expected,
                    key,
                    PROMPT_DELIVERY_TIMEOUT,
                );
            }
            delivery
        }
    };
    let result = delivery
        .map_err(|error| prompt_failure(error.code(), error.delivery_state() != "not_written"))
        .map(|receipt| prompt_evidence(&receipt));
    let _ = surface.detach();
    result
}

/// The failure code of a fresh brief the Host holds for the agent's start:
/// nothing is written yet, the Host writes it once the agent can take it, and
/// it must not be sent again.
pub(crate) const WORKFLOW_PROMPT_HELD_FOR_START: &str = "workflow_prompt_held_for_start";

fn prompt_evidence(
    receipt: &hmux_client::TerminalAgentPromptReceipt,
) -> WorkflowPromptDeliveryEvidenceV1 {
    WorkflowPromptDeliveryEvidenceV1::agent_prompt(
        receipt.terminal_epoch(),
        receipt.input().in_reply_to_record_id.to_string(),
        receipt.input_baseline_output_sequence().to_string(),
        receipt
            .admitted_agent_runtime_revision()
            .map(|revision| revision.to_string()),
    )
}

/// The Host's form of the distinct messages a wake counted behind the
/// worker's prompt.
fn hmux_held_messages(held: &dure_app::HeldMessagesV1) -> hmux_client::HeldMessages {
    hmux_client::HeldMessages {
        count: held.count,
        senders: held
            .senders
            .iter()
            .map(|sender| hmux_client::HeldMessageSender {
                agent_id: sender.agent_id.clone(),
                label: sender.label.clone(),
                decision_answer: sender.decision_answer,
                messages: sender.messages,
            })
            .collect(),
    }
}

fn expected_conversation(
    request: &WorkflowPromptDeliveryRequestV1,
    provider_conversation_id: &str,
) -> Result<ProviderConversationIdentitySeed, WorkflowPromptDeliveryFailureV1> {
    ProviderConversationIdentitySeed::new(
        request.session.provider_id.as_str(),
        provider_conversation_id,
    )
    .map_err(|_| prompt_failure("workflow_prompt_delivery_invalid", false))
}

fn workflow_session_fence(
    session: &WorkflowSessionGenerationV1,
) -> Result<SessionFence, WorkflowPromptDeliveryFailureV1> {
    Ok(SessionFence {
        workspace_id: session.workspace_id.clone(),
        session_id: session.session_id.clone(),
        runner_principal: session.runner_principal.clone(),
        runner_instance: session.runner_instance.clone(),
        channel_epoch: session
            .channel_epoch
            .parse()
            .map_err(|_| prompt_failure("workflow_prompt_delivery_invalid", false))?,
        host_instance_id: session.host_instance_id.clone(),
        terminal_epoch: session.terminal_epoch.clone(),
    })
}

fn exact_observer_matches(
    attachment: &hmux_client::ObserverAttachment,
    expected: &WorkflowSessionGenerationV1,
) -> bool {
    exact_descriptor_matches(&attachment.session, expected)
        && attachment.negotiation.agent_runtime_state_projection
}

fn exact_descriptor_matches(
    actual: &SessionDescriptor,
    expected: &WorkflowSessionGenerationV1,
) -> bool {
    actual.session_class == SessionClass::Managed
        && actual.lifecycle == SessionLifecycle::Ready
        && actual.session_id == expected.session_id
        && actual.workspace_id == expected.workspace_id
        && actual.provider_id == expected.provider_id.as_str()
        && actual.runner_principal == expected.runner_principal
        && actual.runner_instance == expected.runner_instance
        && actual.channel_epoch == expected.channel_epoch
        && actual.host_instance_id == expected.host_instance_id
        && actual.terminal_epoch == expected.terminal_epoch
}

fn wait_for_prompt_activity(
    observer: &mut LocalSessionObserver,
    terminal_epoch: &str,
    baseline: u64,
    mut last_output_seq: String,
    timed_out: &AtomicBool,
) -> Result<WorkflowPromptActivityReceiptV1, WorkflowPromptActivityFailureV1> {
    let mut last_value = parse_output_seq(&last_output_seq, &last_output_seq)?;
    loop {
        match observer.read_event() {
            Ok(Some(ObserverEvent::Output(output))) => {
                if output.terminal_epoch != terminal_epoch {
                    return Err(activity_failure(
                        "workflow_prompt_state_stale",
                        &last_output_seq,
                    ));
                }
                let value = parse_output_seq(&output.output_seq, &last_output_seq)?;
                if value < last_value {
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &last_output_seq,
                    ));
                }
                last_value = value;
                last_output_seq = output.output_seq;
                if value > baseline {
                    return Ok(activity_observed(&last_output_seq));
                }
            }
            Ok(Some(ObserverEvent::Snapshot(snapshot))) => {
                if snapshot.terminal_epoch != terminal_epoch {
                    return Err(activity_failure(
                        "workflow_prompt_state_stale",
                        &last_output_seq,
                    ));
                }
                let value = parse_output_seq(&snapshot.sequence_through, &last_output_seq)?;
                if value < last_value {
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &last_output_seq,
                    ));
                }
                last_value = value;
                last_output_seq = snapshot.sequence_through;
                if value > baseline {
                    return Ok(activity_observed(&last_output_seq));
                }
            }
            Ok(Some(ObserverEvent::AgentRuntimeState(state))) => {
                if state.terminal_epoch != terminal_epoch {
                    return Err(activity_failure(
                        "workflow_prompt_state_stale",
                        &last_output_seq,
                    ));
                }
                let value = parse_output_seq(&state.observed_through_output_seq, &last_output_seq)?;
                if value < last_value {
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &last_output_seq,
                    ));
                }
                last_value = value;
                last_output_seq = state.observed_through_output_seq;
                if value > baseline {
                    return Ok(activity_observed(&last_output_seq));
                }
            }
            Ok(Some(ObserverEvent::ReplayGap(gap))) => {
                let current = parse_output_seq(&gap.current_output_seq, &last_output_seq)?;
                if current < last_value {
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &last_output_seq,
                    ));
                }
                return Err(activity_failure(
                    "workflow_prompt_activity_replay_gap",
                    &gap.current_output_seq,
                ));
            }
            Ok(Some(ObserverEvent::Exit(exit))) => {
                let final_output_seq = parse_output_seq(&exit.final_output_seq, &last_output_seq)?;
                if final_output_seq < last_value {
                    return Err(activity_failure(
                        "workflow_prompt_activity_sequence_regressed",
                        &last_output_seq,
                    ));
                }
                return Err(activity_failure(
                    "workflow_prompt_provider_exited",
                    &exit.final_output_seq,
                ));
            }
            Ok(Some(ObserverEvent::ProviderConversationIdentity(_))) => {}
            Ok(None) => {
                if timed_out.load(Ordering::Acquire) {
                    return Ok(activity_stalled(&last_output_seq));
                }
                return Err(activity_failure(
                    "workflow_prompt_provider_exited",
                    &last_output_seq,
                ));
            }
            Err(error) => {
                if timed_out.load(Ordering::Acquire) {
                    return Ok(activity_stalled(&last_output_seq));
                }
                return Err(activity_failure(error.code(), &last_output_seq));
            }
        }
    }
}

fn parse_output_seq(value: &str, last_valid: &str) -> Result<u64, WorkflowPromptActivityFailureV1> {
    if value.is_empty()
        || value.len() > 20
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value != "0" && value.starts_with('0'))
    {
        return Err(activity_failure(
            "workflow_prompt_activity_sequence_invalid",
            last_valid,
        ));
    }
    value
        .parse()
        .map_err(|_| activity_failure("workflow_prompt_activity_sequence_invalid", last_valid))
}

fn activity_observed(output_seq: &str) -> WorkflowPromptActivityReceiptV1 {
    WorkflowPromptActivityReceiptV1 {
        state: WorkflowPromptActivityStateV1::Observed,
        observed_output_seq: output_seq.into(),
        error_code: None,
    }
}

fn activity_stalled(output_seq: &str) -> WorkflowPromptActivityReceiptV1 {
    WorkflowPromptActivityReceiptV1 {
        state: WorkflowPromptActivityStateV1::Stalled,
        observed_output_seq: output_seq.into(),
        error_code: Some("workflow_prompt_stalled".into()),
    }
}

fn activity_failure(code: impl Into<String>, output_seq: &str) -> WorkflowPromptActivityFailureV1 {
    WorkflowPromptActivityFailureV1::new(code, output_seq).unwrap_or_else(|_| {
        WorkflowPromptActivityFailureV1::new("workflow_prompt_activity_failed", "0")
            .expect("static prompt activity failure is valid")
    })
}

fn failure(code: impl Into<String>) -> WorkflowSessionLaunchFailureV1 {
    WorkflowSessionLaunchFailureV1::new(code).expect("static launch failure code is valid")
}

fn rejected_failure(code: impl Into<String>) -> WorkflowSessionLaunchFailureV1 {
    WorkflowSessionLaunchFailureV1::rejected(code).expect("launch failure code is valid")
}

fn prompt_failure(
    code: impl Into<String>,
    may_have_written: bool,
) -> WorkflowPromptDeliveryFailureV1 {
    WorkflowPromptDeliveryFailureV1::new(code, may_have_written).unwrap_or_else(|_| {
        WorkflowPromptDeliveryFailureV1::new("workflow_prompt_delivery_failed", may_have_written)
            .expect("static prompt delivery failure code is valid")
    })
}

#[cfg(test)]
mod prompt_delivery_integration_tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use dure_app::{ProviderIdV1, RuntimeKindIdV1, WorkflowPromptDeliveryOperationV1};
    use hmux_client::{
        ManagedSessionStopper, ManagedStopOutcome, ManagedStopRequest, PermissionMode,
    };

    /// The Hub's launch-prompt watch against a real Host: the reports Codex's
    /// native driver sends for a signed-out account (readiness, then its
    /// sign-in screen) settle the watch as `InputRequired`, and the first turn
    /// after sign-in settles a later watch as `TakenUp`. Claude's hook reports
    /// a turn start before its sign-in failure, so its watch waits out a
    /// refusal window before it believes the turn.
    #[tokio::test]
    #[ignore = "requires DURE_QA_HMUX_RUNTIME"]
    async fn launch_prompt_watch_reads_the_providers_own_host_reports() {
        let runtime = dunce::canonicalize(PathBuf::from(
            std::env::var_os("DURE_QA_HMUX_RUNTIME")
                .expect("DURE_QA_HMUX_RUNTIME must point to hmux-runtime"),
        ))
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = dunce::canonicalize(state.path()).unwrap();
        let provider = state.path().join("codex");
        write_fixture_executable(&provider, b"#!/bin/sh\nexec sleep 60\n");
        let created = ManagedSessionCreator::new(&runtime)
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    "dure-launch-prompt-watch-create",
                    "dure-launch-prompt-watch",
                    "dure-launch-prompt-watch-workspace",
                    "codex",
                    PermissionMode::Default,
                    &cwd,
                    vec![provider.to_string_lossy().into_owned()],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let descriptor = created.session().descriptor().clone();
        let session = WorkflowSessionGenerationV1 {
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch: descriptor.channel_epoch.clone(),
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: descriptor.terminal_epoch.clone(),
        };
        let report = |activity, attention| {
            let reporter = hmux_client::ManagedAgentStateReporter::new(
                &runtime,
                &cwd,
                hmux_client::ReportWait::Patient,
            )
            .with_discovery_root(&discovery_root);
            let request =
                hmux_client::ManagedAttachRequest::new(&session.session_id, &session.workspace_id)
                    .unwrap();
            let fence = workflow_session_fence(&session).unwrap();
            let report = hmux_client::AgentStateReport {
                activity,
                attention,
                working_ttl_ms: (activity == hmux_client::AgentRuntimeActivity::Working)
                    .then_some(hmux_client::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
                ..startup_gate_report()
            };
            tokio::task::spawn_blocking(move || {
                reporter
                    .report_agent_state_for_fence(request, report, fence)
                    .unwrap()
            })
        };
        let watch = |session: WorkflowSessionGenerationV1| {
            let launcher =
                HmuxWorkflowSessionLauncher::new(runtime.clone(), discovery_root.clone());
            tokio::spawn(async move {
                launcher
                    .observe_launch_prompt(session, LaunchPromptWatch::TurnStart)
                    .await
            })
        };

        let signed_out = watch(session.clone());
        // The driver's readiness report is not evidence either way.
        report(
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::None,
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!signed_out.is_finished(), "readiness settled the watch");
        report(
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::InputRequired,
        )
        .await
        .unwrap();
        let signed_out = tokio::time::timeout(Duration::from_secs(10), signed_out)
            .await
            .expect("the sign-in report did not reach the watch")
            .unwrap();

        report(
            hmux_client::AgentRuntimeActivity::Working,
            hmux_client::AgentRuntimeAttention::None,
        )
        .await
        .unwrap();
        let signed_in = tokio::time::timeout(Duration::from_secs(10), watch(session.clone()))
            .await
            .expect("the first turn did not reach the watch")
            .unwrap();

        // Claude's turn start waits out its refusal window: a sign-in
        // failure inside it stops the prompt, and a turn that outlasts it
        // took the prompt up.
        let refusable = |session: WorkflowSessionGenerationV1| {
            let discovery_root = discovery_root.clone();
            tokio::task::spawn_blocking(move || {
                observe_launch_prompt(
                    &discovery_root,
                    &session,
                    Duration::from_secs(30),
                    LaunchPromptWatch::TurnStartUnrefusedFor(Duration::from_secs(2)),
                )
            })
        };
        let refused = refusable(session.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!refused.is_finished(), "a turn start settled the watch");
        report(
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::InputRequired,
        )
        .await
        .unwrap();
        let refused = tokio::time::timeout(Duration::from_secs(10), refused)
            .await
            .expect("the sign-in failure did not reach the watch")
            .unwrap();
        report(
            hmux_client::AgentRuntimeActivity::Working,
            hmux_client::AgentRuntimeAttention::None,
        )
        .await
        .unwrap();
        let started = std::time::Instant::now();
        let unrefused = tokio::time::timeout(Duration::from_secs(10), refusable(session.clone()))
            .await
            .expect("the refusal window did not end the watch")
            .unwrap();
        assert!(started.elapsed() >= Duration::from_secs(2));

        let stop = ManagedStopRequest::new(
            "dure-launch-prompt-watch-stop",
            &descriptor.session_id,
            &descriptor.workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        })
        .unwrap();
        let stopped = ManagedSessionStopper::new(&runtime, state.path())
            .with_discovery_root(&discovery_root)
            .stop(stop)
            .unwrap();
        assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
        assert_eq!(
            signed_out,
            Some(LaunchPromptObservation::InputRequired(None))
        );
        assert_eq!(signed_in, Some(LaunchPromptObservation::TakenUp));
        assert_eq!(refused, Some(LaunchPromptObservation::InputRequired(None)));
        assert_eq!(unrefused, Some(LaunchPromptObservation::TakenUp));
    }

    /// The backend's watch on a real Host that holds a first prompt: it hears
    /// the prompt typed once the agent reports itself ready, and an agent that
    /// ends first before the Host stops with it. A watch that starts after
    /// that can't know.
    #[tokio::test]
    #[ignore = "requires DURE_QA_HMUX_RUNTIME"]
    async fn a_held_first_prompt_is_followed_to_its_end_on_its_real_host() {
        use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

        let runtime = dunce::canonicalize(PathBuf::from(
            std::env::var_os("DURE_QA_HMUX_RUNTIME")
                .expect("DURE_QA_HMUX_RUNTIME must point to hmux-runtime"),
        ))
        .unwrap();
        for (name, reports_ready, expected) in [
            ("written", true, FirstPrompt::Written),
            ("exited", false, FirstPrompt::LetGo(AgentExited)),
        ] {
            let state = tempfile::tempdir().unwrap();
            let discovery_root = state.path().join("discovery");
            let cwd = dunce::canonicalize(state.path()).unwrap();
            let provider = state.path().join("claude");
            // It ends once told to, or by itself after a minute.
            write_fixture_executable(
                &provider,
                b"#!/bin/sh\ntries=0\nwhile [ ! -e \"$1\" ] && [ $tries -lt 600 ]; do sleep 0.1; \
                  tries=$((tries + 1)); done\n",
            );
            let end = cwd.join("end");
            let created = ManagedSessionCreator::new(&runtime)
                .with_discovery_root(&discovery_root)
                .create(
                    ManagedCreateRequest::new(
                        format!("dure-held-{name}-create"),
                        format!("dure-held-{name}"),
                        format!("dure-held-{name}-workspace"),
                        "claude",
                        PermissionMode::Default,
                        &cwd,
                        vec![
                            provider.to_string_lossy().into_owned(),
                            end.to_string_lossy().into_owned(),
                        ],
                        24,
                        80,
                    )
                    .unwrap(),
                )
                .unwrap();
            let descriptor = created.session().descriptor();
            let session = WorkflowSessionGenerationV1 {
                session_id: descriptor.session_id.clone(),
                workspace_id: descriptor.workspace_id.clone(),
                provider_id: ProviderIdV1::new("claude").unwrap(),
                runner_principal: descriptor.runner_principal.clone(),
                runner_instance: descriptor.runner_instance.clone(),
                channel_epoch: descriptor.channel_epoch.clone(),
                host_instance_id: descriptor.host_instance_id.clone(),
                terminal_epoch: descriptor.terminal_epoch.clone(),
            };
            let held = HmuxWorkflowPromptDeliverer::new(
                discovery_root.clone(),
                Arc::new(crate::provider_extension::test_bundled_provider_registry(
                    "claude",
                    provider.to_str().unwrap(),
                    false,
                )),
            )
            .deliver(WorkflowPromptDeliveryRequestV1 {
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                delivery_idempotency_key: format!("dure-held-{name}-delivery"),
                session: session.clone(),
                intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
                handoff: "the brief".into(),
                start_wait: Some(Duration::from_secs(1)),
            })
            .await
            .unwrap_err();
            assert_eq!(held.code, WORKFLOW_PROMPT_HELD_FOR_START);

            let launcher =
                HmuxWorkflowSessionLauncher::new(runtime.clone(), discovery_root.clone());
            let following = tokio::spawn({
                let session = session.clone();
                async move { launcher.follow_first_prompt(session).await }
            });
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(!following.is_finished(), "{name}: the Host holds it still");
            if reports_ready {
                let reporter = hmux_client::ManagedAgentStateReporter::new(
                    &runtime,
                    &cwd,
                    hmux_client::ReportWait::Patient,
                )
                .with_discovery_root(&discovery_root);
                let request = hmux_client::ManagedAttachRequest::new(
                    &session.session_id,
                    &session.workspace_id,
                )
                .unwrap();
                let fence = workflow_session_fence(&session).unwrap();
                let report = hmux_client::AgentStateReport {
                    activity: hmux_client::AgentRuntimeActivity::Waiting,
                    attention: hmux_client::AgentRuntimeAttention::None,
                    ..startup_gate_report()
                };
                tokio::task::spawn_blocking(move || {
                    reporter.report_agent_state_for_fence(request, report, fence)
                })
                .await
                .unwrap()
                .unwrap();
            } else {
                std::fs::write(&end, "").unwrap();
            }
            let answer = tokio::time::timeout(Duration::from_secs(20), following)
                .await
                .expect("the Host's word did not reach the backend")
                .unwrap();
            std::fs::write(&end, "").unwrap();
            assert_eq!(answer, expected, "{name}");

            // Its Host stops with its agent.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while connect_observer(&discovery_root, &session).is_some() {
                assert!(std::time::Instant::now() < deadline, "{name}: still up");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            let late = HmuxWorkflowSessionLauncher::new(runtime.clone(), discovery_root)
                .follow_first_prompt(session)
                .await;
            assert_eq!(late, FirstPrompt::Unknown, "{name}");
        }
    }

    #[tokio::test]
    #[ignore = "requires DURE_QA_HMUX_RUNTIME"]
    async fn production_codex_prompt_bootstraps_without_a_provider_event() {
        let runtime = dunce::canonicalize(PathBuf::from(
            std::env::var_os("DURE_QA_HMUX_RUNTIME")
                .expect("DURE_QA_HMUX_RUNTIME must point to hmux-runtime"),
        ))
        .unwrap();
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let received_prompt = state.path().join("received-prompt");
        let cwd = dunce::canonicalize(state.path()).unwrap();
        let provider = state.path().join("codex");
        write_fixture_executable(
            &provider,
            b"#!/bin/sh\nstty -echo\nIFS= read -r prompt\nprintf '%s\\n' \"$prompt\" > \"$1\"\nexec sleep 60\n",
        );
        let created = ManagedSessionCreator::new(&runtime)
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    "dure-workflow-agent-prompt-create",
                    "dure-workflow-agent-prompt",
                    "dure-workflow-agent-prompt-workspace",
                    "codex",
                    PermissionMode::Default,
                    &cwd,
                    vec![
                        provider.to_string_lossy().into_owned(),
                        received_prompt.to_string_lossy().into_owned(),
                    ],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        let descriptor = created.session().descriptor();
        let session = WorkflowSessionGenerationV1 {
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch: descriptor.channel_epoch.clone(),
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: descriptor.terminal_epoch.clone(),
        };
        let deliverer = HmuxWorkflowPromptDeliverer::new(
            discovery_root.clone(),
            Arc::new(crate::provider_extension::test_agent_provider_registry(
                provider.to_str().unwrap(),
            )),
        );
        let delivery = tokio::spawn(async move {
            deliverer
                .deliver(WorkflowPromptDeliveryRequestV1 {
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    delivery_idempotency_key: "dure-workflow-agent-prompt-delivery".into(),
                    session,
                    intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
                    handoff: "dure workflow prompt".into(),
                    start_wait: None,
                })
                .await
        });
        let evidence = tokio::time::timeout(Duration::from_secs(5), delivery)
            .await
            .expect("process-observed Codex prompt delivery timed out")
            .unwrap()
            .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let written_prompt = loop {
            if let Ok(contents) = std::fs::read_to_string(&received_prompt) {
                break Some(contents);
            }
            if std::time::Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };

        let stop = ManagedStopRequest::new(
            "dure-workflow-agent-prompt-stop",
            &descriptor.session_id,
            &descriptor.workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        })
        .unwrap();
        let stopped = ManagedSessionStopper::new(&runtime, state.path())
            .with_discovery_root(&discovery_root)
            .stop(stop)
            .unwrap();
        assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
        assert_eq!(written_prompt.as_deref(), Some("dure workflow prompt\n"));

        let WorkflowPromptDeliveryEvidenceV1::AgentPrompt(agent_prompt) = evidence else {
            panic!("Dure used the legacy multi-write controller prompt path");
        };
        assert_eq!(
            agent_prompt.operation,
            WorkflowPromptDeliveryOperationV1::AgentPrompt
        );
        assert_eq!(agent_prompt.terminal_epoch, descriptor.terminal_epoch);
    }
}

#[cfg(all(test, unix))]
mod late_host_tests {
    use super::*;
    use crate::late_host::{Answer, Fixture};
    use dure_app::ProviderIdV1;

    /// A launch reports its gate once, so it waits past a Host's late hello
    /// instead of leaving the person's question unseen (#3588).
    #[tokio::test]
    async fn a_launch_waits_for_a_host_that_answers_its_gate_report_late() {
        let host = Fixture::new();
        let served = host.host(vec![Answer::LeavesHello, Answer::AppliesReport]);
        let fence = host.fence();
        let session = WorkflowSessionGenerationV1 {
            session_id: fence.session_id,
            workspace_id: fence.workspace_id,
            provider_id: ProviderIdV1::new("codex").unwrap(),
            runner_principal: fence.runner_principal,
            runner_instance: fence.runner_instance,
            channel_epoch: fence.channel_epoch.to_string(),
            host_instance_id: fence.host_instance_id,
            terminal_epoch: fence.terminal_epoch,
        };

        HmuxWorkflowSessionLauncher::new(host.runtime(), host.path().join("discovery"))
            .report_startup_gate(session, AgentSpawnStartupGateKindV1::WorkspaceTrust)
            .await
            .unwrap();

        let served = served.join().unwrap();
        assert_eq!((served[0].reports, served[1].reports), (0, 1));
    }
}
