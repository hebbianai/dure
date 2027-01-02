use std::collections::{BTreeMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dure_app::{
    AgentDispatchStopRecordV1, AgentDispatchStopStateV1, AgentDispatchStopStore, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentProviderRuntimeFenceV1,
    AgentQueuedTurnStore, AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1,
    AgentRuntimeDeferredTargetV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    AgentStartCauseV1, AgentTimelineStore, OperationIdV1,
};
use futures_util::FutureExt;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::ServiceState;
use crate::agent_conversation::continuation::turn_left_without_provider;
use crate::agent_runtime_close_apply::CloseDriveOutcome;
use crate::agent_runtime_projection::{self, AgentRuntimeObservedV1};
use crate::agent_runtime_transition_apply::TransitionDriveOutcome;
use crate::claude_structured_runtime::ClaudeStructuredRuntimeErrorV1;
use crate::runtime_login_failures::WaitsFor;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

mod ended_chat;

const AUTHORITY_RETRY: Duration = Duration::from_millis(100);
const RECOVERY_RETRY_MIN: Duration = Duration::from_millis(50);
/// A candidate that keeps failing on the same durable step is re-decided at
/// most this often. Each attempt may prepare credentials, read provider state
/// and start a Host, so an unbounded one-second retry of a step that cannot
/// converge kept the control plane busy with every Agent idle
/// (hebbianai/dure#621). The worker's own timer still ends every wait, so the
/// convergence contract below holds without a wake.
const RECOVERY_RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// A lifecycle operation whose drive failed after admission must converge
/// without an external kick: wakes are lossy (one notify is consumed per
/// scan), and an 'admitted' transition has no API that can move it. A stuck
/// chat-to-terminal switch once wedged an agent for 90+ minutes because no
/// further wake ever arrived (2026-08-31). Tests shorten the interval so the
/// convergence contract is provable in real time.
const RECOVERY_RESCAN_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(30)
};
/// How long an ask waits when the last answered ask left the same runtime
/// without a provider. Asking again sooner could only repeat that outcome (a
/// missing credential, a recorded launch failure) while each completion wakes
/// the asker again, so it waits out the longest recovery backoff. Tests
/// shorten it so the wait is provable in real time.
const UNRECOVERED_RUNTIME_HOLD: Duration = if cfg!(test) {
    Duration::from_secs(5)
} else {
    RECOVERY_RETRY_MAX
};

/// Restores selected structured runtimes once at startup, except a Chat that
/// ended with nothing waiting for it (`ended_chat`), then owns recovery
/// for lifecycle operations admitted during this service lifetime. A converged
/// runtime is a candidate again only when input waits for it and no provider
/// takes it (`request_stable`). Dropping the coordinator aborts all child
/// tasks during control-plane shutdown.
pub(crate) async fn run(state: Arc<ServiceState>) {
    // Conversation handoffs of switches that finished or vanished while no
    // backend ran end before any switch is driven again.
    crate::agent_runtime_transition_apply::release_unused_handoffs(&state, None).await;
    let mut active = HashSet::new();
    let mut workers = JoinSet::new();
    let wakes = RecoveryWakes::default();
    let candidates = wait_for_candidates(&state, &wakes, RecoveryScan::Startup).await;
    spawn_candidates(
        &state,
        &wakes,
        RecoveryScan::Startup,
        candidates,
        &mut active,
        &mut workers,
    );

    loop {
        if workers.is_empty() {
            tokio::select! {
                () = wakes.notified(&state) => {}
                () = tokio::time::sleep(RECOVERY_RESCAN_INTERVAL) => {}
            }
            let candidates = wait_for_candidates(&state, &wakes, RecoveryScan::Incomplete).await;
            spawn_candidates(
                &state,
                &wakes,
                RecoveryScan::Incomplete,
                candidates,
                &mut active,
                &mut workers,
            );
            continue;
        }
        tokio::select! {
            () = wakes.notified(&state) => {
                let candidates =
                    wait_for_candidates(&state, &wakes, RecoveryScan::Incomplete).await;
                spawn_candidates(
                    &state,
                    &wakes,
                    RecoveryScan::Incomplete,
                    candidates,
                    &mut active,
                    &mut workers,
                );
            }
            () = tokio::time::sleep(RECOVERY_RESCAN_INTERVAL) => {
                let candidates =
                    wait_for_candidates(&state, &wakes, RecoveryScan::Incomplete).await;
                spawn_candidates(
                    &state,
                    &wakes,
                    RecoveryScan::Incomplete,
                    candidates,
                    &mut active,
                    &mut workers,
                );
            }
            completed = workers.join_next() => {
                match completed {
                    Some(Ok(completed)) => {
                        active.remove(&completed.agent_id);
                        state.goal_wakeup.notify_one();
                        let candidates =
                            wait_for_candidates(&state, &wakes, RecoveryScan::Incomplete).await;
                        spawn_candidates(
                            &state,
                            &wakes,
                            RecoveryScan::Incomplete,
                            candidates,
                            &mut active,
                            &mut workers,
                        );
                    }
                    Some(Err(_)) => {
                        workers.abort_all();
                        while workers.join_next().await.is_some() {}
                        active.clear();
                        let candidates =
                            wait_for_candidates(&state, &wakes, RecoveryScan::Startup).await;
                        spawn_candidates(
                            &state,
                            &wakes,
                            RecoveryScan::Startup,
                            candidates,
                            &mut active,
                            &mut workers,
                        );
                    }
                    None => active.clear(),
                }
            }
        }
    }
}

/// A failed restart is a session exit with the provider's last reason.
/// As on Resume, keep it on one line and within the error message budget.
/// Only write on the exact runtime the failed launch left behind.
pub(crate) async fn record_failed_restart(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    runtime: &AgentProviderRuntimeFenceV1,
    error: &StructuredProviderRuntimeErrorV1,
) {
    let reason = failed_restart_reason(binding.provider_id.as_str(), error.detail.as_deref());
    let _ = state
        .agent_conversations
        .service()
        .record_session_ended(&binding.interaction_session_id, runtime, &reason)
        .await;
}

fn failed_restart_reason(provider: &str, detail: Option<&str>) -> String {
    let code = crate::managed_provider_connection::LAUNCH_FAILED;
    // A later switch may give this conversation another provider. Keep
    // the one that actually spoke alongside its words in the exit reason.
    // Clients quote the detail as the provider's own words, which a code of
    // our connection driver is not. The failed session keeps that one.
    let said = detail.map(str::trim).filter(|detail| {
        !detail.is_empty() && !detail.starts_with(crate::codex_connection_driver::ERROR_PREFIX)
    });
    match said {
        Some(detail) => crate::wire_error_message(&format!("{code}: {provider}: {detail}"), code),
        None => format!("{code}: {provider}"),
    }
}

#[cfg(test)]
#[test]
fn a_failed_restart_quotes_the_provider_and_never_the_driver() {
    let launch = crate::managed_provider_connection::LAUNCH_FAILED;
    let reason = |detail| failed_restart_reason("codex", detail);
    assert_eq!(
        reason(Some("out of credits")),
        format!("{launch}: codex: out of credits")
    );
    let driver = format!(
        "{}upstream_exited",
        crate::codex_connection_driver::ERROR_PREFIX
    );
    for nothing_said in [None, Some(" "), Some(driver.as_str())] {
        assert_eq!(reason(nothing_said), format!("{launch}: codex"));
    }
}

/// Records a refusal under the Agent operation lock, for automatic recovery
/// and explicit Resume alike. A failed launch or login check may already
/// have replaced the binding. Only the successor may be held. Returns
/// true if the worker must stop retrying on backoff.
pub(crate) async fn keep_refusal(
    state: &ServiceState,
    asked: &AgentInteractionBindingV1,
    refused: &StructuredProviderRuntimeErrorV1,
) -> bool {
    use StructuredProviderRuntimeErrorKindV1 as Kind;
    let requests = &state.stable_runtime_requests;
    if let Some(failed) = refused.failed_relaunch.as_deref() {
        requests.hold(&asked.agent_id, failed.clone(), Retry::Resume);
        record_failed_restart(state, asked, failed, refused).await;
        // The store holds the binding the failed relaunch wrote.
        if let Some(binding) = stable_structured_binding(state, &asked.agent_id)
            .await
            .filter(|binding| &binding.runtime == failed)
        {
            keep_park(state, &binding, refused).await;
        }
        return true;
    }
    match refused.kind {
        // An unrelated durable refusal keeps its own recovery policy. Its
        // timed retry may not clear it, so input queued for it waits on a
        // person too, unless it is the start hold, which ends by itself
        // (#3099).
        Kind::ExplicitRecoveryRequired
            if !matches!(requests.retry(asked), Some(Retry::Resume | Retry::Once)) =>
        {
            // A relaunch the attach tried may have written the binding it
            // refused, as Claude's does before its host attach.
            if let Some(binding) = stable_structured_binding(state, &asked.agent_id).await {
                keep_park(state, &binding, refused).await;
            }
            return true;
        }
        Kind::ExplicitRecoveryRequired
        | Kind::RequestInvalid
        | Kind::StopFailed
        | Kind::SourceBusy => {}
        kind if kind.is_login_failure() => {}
        _ => return false,
    }
    let binding = match agent_runtime_projection::read_locked(state, &asked.agent_id).await {
        Ok(AgentRuntimeObservedV1::Stable { authority, .. }) => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => binding,
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => return true,
        },
        Ok(_) => return true,
        Err(_) => asked.clone(),
    };
    if !refused.kind.is_login_failure() {
        requests.hold(&asked.agent_id, binding.runtime.clone(), Retry::Resume);
        keep_park(state, &binding, refused).await;
        return true;
    }
    // Signing in again needs no explicit Resume (#670). A failed login
    // supersedes any park on the previous runtime.
    requests.hold(
        &asked.agent_id,
        binding.runtime.clone(),
        Retry::After(Instant::now()),
    );
    if state.agent_conversation_runtimes.keep_login_failure(
        &binding,
        &refused.code,
        refused_check(refused),
    ) {
        let _ = state
            .agent_conversations
            .publish_recovery_change(&asked.agent_id)
            .await;
    }
    true
}

/// Whether a Resume by itself starts a runtime refused with `refused` again
/// (#3870). It only repeats an invalid request, a creation Hmux refused, and
/// a refusal whose cause someone must fix first: no room for Claude's
/// program, that program changed, or the provider's program gone.
fn waits_for(refused: &StructuredProviderRuntimeErrorV1) -> WaitsFor {
    let repeated = refused.kind == StructuredProviderRuntimeErrorKindV1::RequestInvalid
        || [
            ClaudeStructuredRuntimeErrorV1::RuntimeNoRoom.code(),
            ClaudeStructuredRuntimeErrorV1::RuntimeChanged.code(),
            crate::managed_structured_runtime::RECOVERY_REQUIRED,
            crate::managed_structured_runtime::CREATE_REJECTED,
        ]
        .contains(&refused.code.as_str());
    if repeated {
        WaitsFor::Person
    } else {
        WaitsFor::Resume
    }
}

/// Keeps that only a person can start `binding`'s runtime again after its
/// refusal, so input queued for it waits on that person (#2662), as
/// [`waits_for`] says, and tells the conversation's readers when that is new.
/// It writes nothing to the conversation: a session exit there would end an
/// active goal and read as an ended provider to every other reader, for a
/// runtime a later attach of the same generation may take again. The start
/// hold is no such refusal: it ends by itself (#3099), and its own session
/// exit says so.
async fn keep_park(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    refused: &StructuredProviderRuntimeErrorV1,
) {
    if refused.code == crate::launch_failures::STARTS_FAILED {
        return;
    }
    if state
        .agent_conversation_runtimes
        .keep_park(binding, &refused.code, waits_for(refused))
    {
        let _ = state
            .agent_conversations
            .publish_recovery_change(&binding.agent_id)
            .await;
    }
}

/// The Agent's structured binding, as the store holds it under the Agent
/// operation lock.
async fn stable_structured_binding(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Option<AgentInteractionBindingV1> {
    match agent_runtime_projection::read_locked(state, agent_id).await {
        Ok(AgentRuntimeObservedV1::Stable { authority, .. }) => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => Some(binding),
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => None,
        },
        _ => None,
    }
}

/// The check of the account's folder a login that can't be used failed, as
/// the runtime's refusal carries it from preparing that folder, when it is
/// one of the closed list the clients word (#2662).
pub(crate) fn refused_check(refused: &StructuredProviderRuntimeErrorV1) -> Option<&'static str> {
    (refused.kind == StructuredProviderRuntimeErrorKindV1::CredentialUnavailable)
        .then(|| crate::runtime_login_failures::preparation_check(refused.detail.as_deref()))
        .flatten()
}

/// Asks for the Agent's selected structured runtime to be relaunched: durable
/// input waits for it and no provider takes it, as when its provider process
/// ended (hebbianai/dure#777). The relaunch goes through `attach_existing`,
/// as a client's recover does, so input reaches an Agent no client watches;
/// a runtime that hibernated is woken where it stopped instead when its
/// conversation holds queued input (hebbianai/dure#2071). Its completion
/// wakes the conversation loop to start the input. A timed hold retains
/// the ask (#670). An explicit Resume wakes the queue by registration.
pub(crate) async fn request_stable(state: &ServiceState, agent_id: &AgentIdV1) {
    // An Agent without a conversation has no input waiting. A binding that
    // could not be read is asked for without a hold: the worker reads it.
    let runtime = match state.store.agent_interaction_for_agent(agent_id).await {
        Ok(Some(binding)) => Some(binding.runtime),
        Ok(None) => return,
        Err(_) => None,
    };
    if state
        .stable_runtime_requests
        .ask(agent_id, runtime.as_ref())
    {
        state.agent_runtime_recovery_wake.notify_one();
    }
}

/// Asks for stable runtimes, from the conversation loop to this coordinator.
#[derive(Default)]
pub(crate) struct StableRuntimeRequests(Mutex<StableRuntimeRequestState>);

#[derive(Default)]
struct StableRuntimeRequestState {
    /// When each Agent's ask is due: when it was made, or when the hold on
    /// its runtime ends. An ask is answered by the first worker that starts
    /// once it is due: one already running may have decided before the
    /// provider ended.
    asked: BTreeMap<AgentIdV1, Instant>,
    /// The exact runtime an Agent's last answered ask left without a
    /// provider and when recovery may try it again.
    unrecovered: BTreeMap<AgentIdV1, (AgentProviderRuntimeFenceV1, Retry)>,
}

#[derive(Clone, Copy)]
enum Retry {
    After(Instant),
    /// The worker owes one retry on its ordinary backoff.
    Once,
    /// Only an explicit Resume may try this runtime again.
    Resume,
}

impl StableRuntimeRequestState {
    /// Whether a worker that started at `started` answers the Agent's ask.
    fn answered_by(&self, agent_id: &AgentIdV1, started: Instant) -> bool {
        self.asked.get(agent_id).is_some_and(|due| *due <= started)
    }
}

impl StableRuntimeRequests {
    /// Records the ask unless an outstanding one is due no later. True when
    /// it is due now: the coordinator has to be woken. A held ask is due
    /// later, and the coordinator's rescan starts its worker then. `None` is
    /// a runtime that could not be read, which no hold applies to.
    fn ask(&self, agent_id: &AgentIdV1, runtime: Option<&AgentProviderRuntimeFenceV1>) -> bool {
        let Ok(mut requests) = self.0.lock() else {
            return false;
        };
        let now = Instant::now();
        let due = match requests.unrecovered.get(agent_id) {
            Some((left, retry)) if Some(left) == runtime => match retry {
                Retry::After(at) => (*at + UNRECOVERED_RUNTIME_HOLD).max(now),
                Retry::Once => now,
                Retry::Resume => return false,
            },
            _ => now,
        };
        // The worker that would answer this ask answers the outstanding one.
        if requests.answered_by(agent_id, due) {
            return false;
        }
        requests.asked.insert(agent_id.clone(), due);
        due == now
    }

    fn retry(&self, binding: &AgentInteractionBindingV1) -> Option<Retry> {
        let mut requests = self.0.lock().ok()?;
        let (runtime, retry) = requests.unrecovered.get(&binding.agent_id)?;
        if runtime == &binding.runtime {
            return Some(*retry);
        }
        // Only a worker under the operation lock can confirm a successor.
        requests.unrecovered.remove(&binding.agent_id);
        None
    }

    /// Whether recovery tried `binding`'s runtime and left it without a
    /// provider.
    pub(crate) fn left_without_provider(&self, binding: &AgentInteractionBindingV1) -> bool {
        self.0.lock().is_ok_and(|requests| {
            requests
                .unrecovered
                .get(&binding.agent_id)
                .is_some_and(|(runtime, retry)| {
                    runtime == &binding.runtime && !matches!(retry, Retry::Once)
                })
        })
    }

    #[cfg(all(test, unix))]
    pub(crate) fn leave_without_provider(&self, binding: &AgentInteractionBindingV1) {
        self.hold(&binding.agent_id, binding.runtime.clone(), Retry::Resume);
    }

    /// A relaunch can rotate the binding even when it fails. Follow the
    /// exact successor so neither a new generation nor queued input buys
    /// another retry. A different selection is free to recover.
    fn hold(&self, agent: &AgentIdV1, runtime: AgentProviderRuntimeFenceV1, retry: Retry) {
        if let Ok(mut requests) = self.0.lock() {
            requests.unrecovered.insert(agent.clone(), (runtime, retry));
        }
    }

    pub(crate) fn resumed(&self, agent: &AgentIdV1) {
        if let Ok(mut requests) = self.0.lock() {
            requests.unrecovered.remove(agent);
        }
    }

    #[cfg(test)]
    pub(crate) fn has_pending(&self, agent: &AgentIdV1) -> bool {
        self.0
            .lock()
            .is_ok_and(|requests| requests.asked.contains_key(agent))
    }

    /// Agents with an ask due now. They stay listed until answered.
    fn due(&self) -> Vec<AgentIdV1> {
        let now = Instant::now();
        self.0
            .lock()
            .map(|requests| {
                requests
                    .asked
                    .iter()
                    .filter(|(_, due)| **due <= now)
                    .map(|(agent_id, _)| agent_id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether a worker that started at `started` answers the Agent's ask.
    fn answers(&self, agent_id: &AgentIdV1, started: Instant) -> bool {
        self.0
            .lock()
            .is_ok_and(|requests| requests.answered_by(agent_id, started))
    }

    fn answer(
        &self,
        agent_id: &AgentIdV1,
        started: Instant,
        unrecovered: Option<AgentProviderRuntimeFenceV1>,
    ) {
        let Ok(mut requests) = self.0.lock() else {
            return;
        };
        if !requests.answered_by(agent_id, started) {
            return;
        }
        requests.asked.remove(agent_id);
        // An answer can race a manual Resume or fail to read the store.
        // It cannot clear a park the Agent operation lock protects.
        if matches!(requests.unrecovered.get(agent_id), Some((_, Retry::Resume))) {
            return;
        }
        match unrecovered {
            Some(runtime) => {
                requests
                    .unrecovered
                    .insert(agent_id.clone(), (runtime, Retry::After(Instant::now())));
            }
            None => {
                requests.unrecovered.remove(agent_id);
            }
        }
    }
}

/// Answers an ask the finished worker covers, recording whether it left the
/// Agent's conversation with a provider that takes its input.
async fn answer_stable_request(state: &ServiceState, agent_id: &AgentIdV1, started: Instant) {
    if !state.stable_runtime_requests.answers(agent_id, started) {
        return;
    }
    let unrecovered = match state.store.agent_interaction_for_agent(agent_id).await {
        Ok(Some(binding))
            if !state
                .agent_conversation_runtimes
                .resolve(&binding)
                .is_ok_and(|commands| commands.connection_open()) =>
        {
            Some(binding.runtime)
        }
        _ => None,
    };
    state
        .stable_runtime_requests
        .answer(agent_id, started, unrecovered);
}

/// The coordinator consumes each lossy service wake once and fans it out to
/// its workers. A worker waiting out a failure re-decides only when the wake
/// changed its own durable step.
struct RecoveryWakes(watch::Sender<()>);

impl Default for RecoveryWakes {
    fn default() -> Self {
        Self(watch::channel(()).0)
    }
}

impl RecoveryWakes {
    async fn notified(&self, state: &ServiceState) {
        state.agent_runtime_recovery_wake.notified().await;
        self.0.send_replace(());
    }

    fn subscribe(&self) -> watch::Receiver<()> {
        self.0.subscribe()
    }
}

#[derive(Clone, Copy)]
enum RecoveryScan {
    Startup,
    Incomplete,
}

struct RecoveryWorkerCompletion {
    agent_id: String,
}

async fn wait_for_candidates(
    state: &ServiceState,
    wakes: &RecoveryWakes,
    scan: RecoveryScan,
) -> Vec<AgentIdV1> {
    loop {
        if !state.is_mutation_authority() {
            tokio::select! {
                () = tokio::time::sleep(AUTHORITY_RETRY) => {}
                () = wakes.notified(state) => {}
            }
            continue;
        }
        let parent_candidates = state.store.agent_dispatch_stop_recovery_candidates().await;
        let runtime_candidates = match scan {
            RecoveryScan::Startup => {
                state
                    .store
                    .agent_runtime_startup_recovery_candidates()
                    .await
            }
            RecoveryScan::Incomplete => {
                state
                    .store
                    .agent_runtime_incomplete_recovery_candidates()
                    .await
            }
        };
        match (parent_candidates, runtime_candidates) {
            (Ok(mut parents), Ok(runtime)) => {
                let mut seen = parents
                    .iter()
                    .map(|agent_id| agent_id.as_str().to_owned())
                    .collect::<HashSet<_>>();
                parents.extend(
                    runtime
                        .into_iter()
                        .chain(state.stable_runtime_requests.due())
                        .filter(|agent_id| seen.insert(agent_id.as_str().to_owned())),
                );
                return parents;
            }
            (Err(_), _) | (_, Err(_)) => {
                tokio::select! {
                    () = tokio::time::sleep(RECOVERY_RETRY_MIN) => {}
                    () = wakes.notified(state) => {}
                }
            }
        }
    }
}

fn spawn_candidates(
    state: &Arc<ServiceState>,
    wakes: &RecoveryWakes,
    scan: RecoveryScan,
    candidates: Vec<AgentIdV1>,
    active: &mut HashSet<String>,
    workers: &mut JoinSet<RecoveryWorkerCompletion>,
) {
    for agent_id in candidates {
        let key = agent_id.as_str().to_owned();
        if !active.insert(key.clone()) {
            continue;
        }
        let worker_state = Arc::clone(state);
        let worker_wakes = wakes.subscribe();
        workers.spawn(async move {
            let started = Instant::now();
            recover_agent(
                Arc::clone(&worker_state),
                scan,
                agent_id.clone(),
                worker_wakes,
            )
            .await;
            answer_stable_request(&worker_state, &agent_id, started).await;
            RecoveryWorkerCompletion { agent_id: key }
        });
    }
}

async fn recover_agent(
    state: Arc<ServiceState>,
    mut scan: RecoveryScan,
    agent_id: AgentIdV1,
    mut wakes: watch::Receiver<()>,
) {
    let mut backoff = RecoveryBackoff::default();
    loop {
        if !state.is_mutation_authority() {
            tokio::time::sleep(AUTHORITY_RETRY).await;
            continue;
        }

        let outcome = AssertUnwindSafe(async {
            let agent_guard = state.agent_operations.acquire(&agent_id).await;
            if !state.is_mutation_authority() {
                Err(None)
            } else {
                recover_locked(&state, scan, &agent_id, agent_guard).await
            }
        })
        .catch_unwind()
        .await
        .unwrap_or(Err(None));
        match outcome {
            Ok(RecoveryStep::Complete) => return,
            Ok(RecoveryStep::Continue) => {
                // What this worker just drove to a start is no leftover.
                scan = RecoveryScan::Incomplete;
                backoff = RecoveryBackoff::default();
            }
            Err(subject) => {
                let retry_at = Instant::now() + backoff.failed(subject);
                wait_for_retry(&state, &agent_id, &backoff, &mut wakes, retry_at).await;
            }
        }
    }
}

/// Sleep out a failure's backoff. A wake ends it early only when the Agent's
/// durable step is no longer the one that failed: repeating provider or Host
/// effects for an unrelated wake cannot change their outcome.
async fn wait_for_retry(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    backoff: &RecoveryBackoff,
    wakes: &mut watch::Receiver<()>,
    retry_at: Instant,
) {
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(retry_at) => return,
            Ok(()) = wakes.changed() => {
                let _agent_guard = state.agent_operations.acquire(agent_id).await;
                let observed = observe_locked(state, agent_id)
                    .await
                    .ok()
                    .map(|observation| observation.subject());
                if backoff.superseded_by(observed.as_ref()) {
                    return;
                }
            }
        }
    }
}

/// Consecutive failures on one durable step double the wait up to
/// `RECOVERY_RETRY_MAX`. A failure on another step starts over; a failure
/// that could not read its step counts against the current one.
#[derive(Default)]
struct RecoveryBackoff {
    subject: Option<RecoverySubject>,
    delay: Option<Duration>,
}

impl RecoveryBackoff {
    fn failed(&mut self, subject: Option<RecoverySubject>) -> Duration {
        if let Some(subject) = subject
            && self.subject.as_ref() != Some(&subject)
        {
            self.subject = Some(subject);
            self.delay = None;
        }
        let delay = self.delay.map_or(RECOVERY_RETRY_MIN, |delay| {
            (delay * 2).min(RECOVERY_RETRY_MAX)
        });
        // An active worker excludes the Agent from periodic rescans.
        // A released conversation doesn't send a wake of its own.
        let delay = match self.subject {
            Some(RecoverySubject::Transition {
                state: AgentRuntimeTransitionStateV1::SourceStopped,
                deferred_target: Some(AgentRuntimeDeferredTargetV1::Requested { .. }),
                ..
            }) => delay.min(RECOVERY_RESCAN_INTERVAL),
            _ => delay,
        };
        self.delay = Some(delay);
        delay
    }

    fn superseded_by(&self, observed: Option<&RecoverySubject>) -> bool {
        observed.is_some_and(|observed| self.subject.as_ref() != Some(observed))
    }
}

/// The durable step an attempt decided: one operation in one phase. Phases
/// are finite and advance only through journal writes, so restarting the
/// backoff when the step changes cannot by itself keep a candidate hot.
#[derive(Debug, Eq, PartialEq)]
enum RecoverySubject {
    DispatchStop(OperationIdV1),
    Close(OperationIdV1, AgentRuntimeCloseStateV1),
    Transition {
        operation_id: OperationIdV1,
        state: AgentRuntimeTransitionStateV1,
        deferred_target: Option<AgentRuntimeDeferredTargetV1>,
    },
    Stable(i64),
    Unmanaged,
}

/// What recovery drives for one Agent: an authorized parent stop first,
/// otherwise the newest durable runtime state.
enum RecoveryObservation {
    DispatchStop(Box<AgentDispatchStopRecordV1>),
    Runtime(AgentRuntimeObservedV1),
}

impl RecoveryObservation {
    fn subject(&self) -> RecoverySubject {
        match self {
            Self::DispatchStop(stop) => {
                RecoverySubject::DispatchStop(stop.plan().operation_id().clone())
            }
            Self::Runtime(AgentRuntimeObservedV1::Unmanaged) => RecoverySubject::Unmanaged,
            Self::Runtime(AgentRuntimeObservedV1::Closed { close, .. }) => {
                RecoverySubject::Close(close.intent.operation_id.clone(), close.state)
            }
            Self::Runtime(AgentRuntimeObservedV1::Transitioning { transition, .. }) => {
                RecoverySubject::Transition {
                    operation_id: transition.intent.operation_id.clone(),
                    state: transition.state,
                    deferred_target: transition.deferred_target.clone(),
                }
            }
            Self::Runtime(AgentRuntimeObservedV1::Stable { selection, .. }) => {
                RecoverySubject::Stable(selection.revision)
            }
        }
    }
}

async fn observe_locked(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<RecoveryObservation, ()> {
    if let Some(stop) = state
        .store
        .active_agent_dispatch_stop(agent_id)
        .await
        .map_err(|_| ())?
        && matches!(stop.state(), AgentDispatchStopStateV1::Authorized { .. })
    {
        return Ok(RecoveryObservation::DispatchStop(Box::new(stop)));
    }
    agent_runtime_projection::read_locked(state, agent_id)
        .await
        .map(RecoveryObservation::Runtime)
        .map_err(|_| ())
}

enum RecoveryStep {
    Continue,
    Complete,
}

/// One attempt. A failure names the step it decided, or none when the step
/// could not be read.
async fn recover_locked(
    state: &ServiceState,
    scan: RecoveryScan,
    agent_id: &AgentIdV1,
    agent_guard: crate::agent_operation_lock::AgentGuard,
) -> Result<RecoveryStep, Option<RecoverySubject>> {
    let observation = observe_locked(state, agent_id).await.map_err(|()| None)?;
    let subject = observation.subject();
    drive_observed(state, scan, agent_id, agent_guard, observation)
        .await
        .map_err(|()| Some(subject))
}

async fn drive_observed(
    state: &ServiceState,
    scan: RecoveryScan,
    agent_id: &AgentIdV1,
    agent_guard: crate::agent_operation_lock::AgentGuard,
    observation: RecoveryObservation,
) -> Result<RecoveryStep, ()> {
    let observed = match observation {
        RecoveryObservation::DispatchStop(stop) => {
            return super::agent_dispatch_stop_apply::drive_locked(state, &stop, agent_guard)
                .await
                .map(|_| RecoveryStep::Continue)
                .map_err(|_| ());
        }
        RecoveryObservation::Runtime(observed) => observed,
    };
    let _agent_guard = agent_guard;
    match observed {
        AgentRuntimeObservedV1::Unmanaged => {
            if let Some(record) = state
                .store
                .agent_runtime_checkout(agent_id)
                .await
                .map_err(|_| ())?
                && record.admission == dure_app::SessionCheckoutAdmissionV1::Closing
            {
                dure_session_runtime::CheckoutSessionRuntime::at_root(
                    state.store.as_ref().clone(),
                    state.hmux_identity.runtime_executable_path.clone(),
                    state.hmux_identity.discovery_root.clone(),
                )
                .map_err(|_| ())?
                .close_agent_registration(record.binding)
                .await
                .map_err(|_| ())?;
            }
            Ok(RecoveryStep::Complete)
        }
        AgentRuntimeObservedV1::Closed { close, .. } => {
            if close.state == AgentRuntimeCloseStateV1::Stopped {
                super::agent_runtime_remove_apply::finish_locked(state, &close)
                    .await
                    .map_err(|_| ())?;
                hold_ended_chat(state, agent_id).await;
                return Ok(RecoveryStep::Complete);
            }
            match super::agent_runtime_close_apply::drive_locked(state, &close).await {
                Ok(CloseDriveOutcome::Stopped) | Ok(CloseDriveOutcome::SourceRetained(_)) => {
                    Ok(RecoveryStep::Continue)
                }
                Err(_) => Err(()),
            }
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => {
            let (transition, cause) =
                super::agent_runtime_transition_apply::deferred::wake_for_queued_input(
                    state,
                    *transition,
                )
                .await
                .map_err(|_| ())?;
            let parked = transition.state == AgentRuntimeTransitionStateV1::RepairRequired;
            if parked {
                match super::agent_runtime_transition_apply::retry_parked_chat(state, &transition)
                    .await
                {
                    Ok(true) => return Ok(RecoveryStep::Continue),
                    Ok(false) => {}
                    Err(_) => return Err(()),
                }
            }
            match super::agent_runtime_transition_apply::drive_locked(state, transition, cause)
                .await
            {
                Ok(TransitionDriveOutcome::Committed(_)) => Ok(RecoveryStep::Continue),
                Ok(TransitionDriveOutcome::SourceRetained(_)) => Ok(RecoveryStep::Continue),
                // Observe a newly parked target with its published failure
                // and exact replacement authority before deciding a retry.
                Ok(TransitionDriveOutcome::RepairRequired) if !parked => Ok(RecoveryStep::Continue),
                Ok(TransitionDriveOutcome::RepairRequired) => {
                    hold_ended_chat(state, agent_id).await;
                    Ok(RecoveryStep::Complete)
                }
                Ok(TransitionDriveOutcome::Deferred) | Ok(TransitionDriveOutcome::Superseded) => {
                    Ok(RecoveryStep::Complete)
                }
                Err(_) => Err(()),
            }
        }
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match (selection.interaction_profile, *authority) {
            (
                AgentInteractionProfileV1::StructuredProtocol,
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
            ) => {
                let runtime = state
                    .structured_runtimes
                    .resolve(&selection.provider_id)
                    .ok_or(())?;
                let retry = state.stable_runtime_requests.retry(&binding);
                if matches!(retry, Some(Retry::Resume)) {
                    return Ok(RecoveryStep::Complete);
                }
                if matches!(scan, RecoveryScan::Startup)
                    && ended_chat::stays_ended(state, runtime.as_ref(), &selection, &binding)
                        .await?
                {
                    return Ok(RecoveryStep::Complete);
                }
                // Read first: a relaunch closes the turn its provider left.
                let cause = relaunch_cause(state, &binding).await;
                let attached = match runtime.attach_existing(&selection, &binding).await {
                    Ok(attached) => {
                        state.stable_runtime_requests.resumed(agent_id);
                        attached
                    }
                    Err(error) => {
                        if let Some(failed) = error.failed_relaunch.as_deref()
                            && !matches!(retry, Some(Retry::Once))
                        {
                            state.stable_runtime_requests.hold(
                                agent_id,
                                failed.clone(),
                                Retry::Once,
                            );
                            return Err(());
                        }
                        if keep_refusal(state, &binding, &error).await {
                            return Ok(RecoveryStep::Complete);
                        }
                        return Err(());
                    }
                };
                if attached == binding {
                    return Ok(RecoveryStep::Complete);
                }
                match agent_runtime_projection::read_locked(state, agent_id)
                    .await
                    .map_err(|_| ())?
                {
                    AgentRuntimeObservedV1::Stable {
                        selection: current_selection,
                        authority: current_authority,
                    } if *current_selection == *selection
                        && matches!(
                            &*current_authority,
                            AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                                binding: current_binding,
                            } if current_binding == &attached
                        ) =>
                    {
                        if let Some(cause) = cause {
                            crate::agent_last_start::note_relaunch(
                                &state.store,
                                &binding,
                                &attached,
                                cause,
                            );
                        }
                        Ok(RecoveryStep::Complete)
                    }
                    _ => Err(()),
                }
            }
            (
                AgentInteractionProfileV1::NativeCli,
                AgentRuntimeBindingAuthorityV1::NativeCli { .. },
            ) => Ok(RecoveryStep::Complete),
            _ => Err(()),
        },
    }
}

/// Keeps an ended or permanently parked Chat from waking runtime recovery
/// every `UNRECOVERED_RUNTIME_HOLD` (5 minutes): only an explicit Resume or a
/// replacement that rotates the binding tries it again.
async fn hold_ended_chat(state: &ServiceState, agent_id: &AgentIdV1) {
    if let Ok(Some(binding)) = state.store.agent_interaction_for_agent(agent_id).await {
        state
            .stable_runtime_requests
            .hold(agent_id, binding.runtime, Retry::Resume);
    }
}

/// What starts a Chat whose provider is gone, if this attach has to (#3249).
/// One that ended at rest stays ended until something waits for it, so input in
/// its queue starts it. A turn its provider left is started again without any.
async fn relaunch_cause(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<AgentStartCauseV1> {
    if turn_left_without_provider(state, binding).await.ok()? {
        return Some(AgentStartCauseV1::UnexpectedStop);
    }
    let queued = state
        .store
        .has_queued_agent_turns(&binding.interaction_session_id)
        .await
        .ok()?;
    Some(if queued {
        AgentStartCauseV1::Message
    } else {
        AgentStartCauseV1::UnexpectedStop
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close_step(state: AgentRuntimeCloseStateV1) -> RecoverySubject {
        RecoverySubject::Close(OperationIdV1::new("close-backoff").unwrap(), state)
    }

    #[test]
    fn a_requested_wake_checks_again_within_one_scan_even_after_many_failures() {
        let mut backoff = RecoveryBackoff::default();
        for _ in 0..30 {
            let delay = backoff.failed(Some(RecoverySubject::Transition {
                operation_id: OperationIdV1::new("rest").unwrap(),
                state: AgentRuntimeTransitionStateV1::SourceStopped,
                deferred_target: Some(AgentRuntimeDeferredTargetV1::Requested {
                    operation_id: OperationIdV1::new("wake").unwrap(),
                    requested_at_ms: 10,
                }),
            }));
            assert!(delay <= RECOVERY_RESCAN_INTERVAL);
        }
    }

    #[test]
    fn backoff_grows_on_one_step_and_restarts_when_the_step_changes() {
        let mut backoff = RecoveryBackoff::default();
        let delays = (0..16)
            .map(|_| backoff.failed(Some(close_step(AgentRuntimeCloseStateV1::Admitted))))
            .collect::<Vec<_>>();
        assert_eq!(
            delays[..7],
            [50, 100, 200, 400, 800, 1_600, 3_200].map(Duration::from_millis)
        );
        assert_eq!(delays.last(), Some(&RECOVERY_RETRY_MAX));
        assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));

        // A failure that could not read its step counts against the current one.
        assert_eq!(backoff.failed(None), RECOVERY_RETRY_MAX);
        assert!(!backoff.superseded_by(None));
        assert!(!backoff.superseded_by(Some(&close_step(AgentRuntimeCloseStateV1::Admitted))));

        let advanced = close_step(AgentRuntimeCloseStateV1::Stopped);
        assert!(backoff.superseded_by(Some(&advanced)));
        assert_eq!(backoff.failed(Some(advanced)), RECOVERY_RETRY_MIN);
    }

    #[tokio::test(start_paused = true)]
    async fn an_ask_is_answered_only_by_a_worker_that_started_once_it_is_due() {
        let agent = AgentIdV1::new("agent-asked").unwrap();
        let runtime = |generation: &str| AgentProviderRuntimeFenceV1 {
            runtime_generation: generation.into(),
            provider_epoch: format!("{generation}-epoch"),
        };
        let requests = StableRuntimeRequests::default();
        let before_ask = Instant::now();
        tokio::time::advance(Duration::from_millis(2)).await;
        assert!(requests.ask(&agent, Some(&runtime("runtime-1"))));
        assert!(
            !requests.ask(&agent, Some(&runtime("runtime-1"))),
            "an unanswered ask does not wake the coordinator again"
        );

        // A worker already running may have decided before the provider
        // ended: the ask stays listed for a worker of its own.
        requests.answer(&agent, before_ask, Some(runtime("runtime-1")));
        assert_eq!(requests.due(), std::slice::from_ref(&agent));

        // The next worker answers it, leaving the runtime without a provider.
        let started = Instant::now();
        assert!(requests.answers(&agent, started));
        requests.answer(&agent, started, Some(runtime("runtime-1")));
        assert!(requests.due().is_empty());

        // Asking again for that runtime could only repeat the outcome, so the
        // ask waits out the hold. It is kept, not dropped: the input has no
        // other wake, and a worker started before the hold ends does not
        // answer it.
        assert!(!requests.ask(&agent, Some(&runtime("runtime-1"))));
        assert!(requests.due().is_empty());
        assert!(!requests.answers(&agent, Instant::now()));
        tokio::time::advance(UNRECOVERED_RUNTIME_HOLD).await;
        assert_eq!(requests.due(), std::slice::from_ref(&agent));
        assert!(requests.answers(&agent, Instant::now()));
        requests.answer(&agent, Instant::now(), Some(runtime("runtime-1")));

        // Another runtime, or one that could not be read, is asked for at
        // once, even while a held ask waits; a recovery that left a provider
        // ends the hold.
        assert!(!requests.ask(&agent, Some(&runtime("runtime-1"))));
        assert!(requests.ask(&agent, Some(&runtime("runtime-2"))));
        assert_eq!(requests.due(), std::slice::from_ref(&agent));
        requests.answer(&agent, Instant::now(), Some(runtime("runtime-1")));
        assert!(requests.ask(&agent, None));
        requests.answer(&agent, Instant::now(), None);
        assert!(requests.ask(&agent, Some(&runtime("runtime-1"))));

        // A closed or permanently parked Chat held with Retry::Resume never
        // schedules another 5-minute retry on the same runtime until explicit
        // Resume or a rotated runtime generation.
        requests.hold(&agent, runtime("runtime-1"), Retry::Resume);
        requests.answer(&agent, Instant::now(), Some(runtime("runtime-1")));
        assert!(!requests.ask(&agent, Some(&runtime("runtime-1"))));
        tokio::time::advance(UNRECOVERED_RUNTIME_HOLD * 10).await;
        assert!(requests.due().is_empty());
        assert!(requests.ask(&agent, Some(&runtime("runtime-2"))));
        requests.answer(&agent, Instant::now(), None);
        requests.hold(&agent, runtime("runtime-2"), Retry::Resume);
        assert!(!requests.ask(&agent, Some(&runtime("runtime-2"))));
        requests.resumed(&agent);
        assert!(requests.ask(&agent, Some(&runtime("runtime-2"))));
    }
}
