//! One app-wide recovery authority; the channel-pinned CLI owns lifecycle writes.
//!
//! Its worker activates and recovers this computer's backend. What the app
//! knows of it is one state under one lock ([`Tracked`]): the phase requests
//! wait for, the older backend in the way of this app's own, and how ending
//! that one goes. Requests and windows only read what follows from it.

use std::sync::{Arc, Mutex as StdMutex, MutexGuard, OnceLock, PoisonError};

use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{Duration, Instant};

use crate::dure_backend_transport::BackendProfile;
use crate::dure_cli_install::previous_backend::{
    read_older_backend, End, OlderBackend, ShownPreviousBackend,
};
use crate::dure_cli_install::{BackendReconcileError, ReconciledBackendAuthority};

const STABLE_RESET_AFTER: Duration = Duration::from_secs(30);
const RECOVERY_JOIN_TIMEOUT: Duration = Duration::from_secs(45);
const RETRY_DELAYS: [u64; 6] = [1, 2, 4, 8, 16, 30];
/// When the releases nothing uses are cleaned up after the app's start, each
/// counted from the one before. The panes come back first, and a backend an
/// update replaced has ended by then. On a Mac the first cleanup sets releases
/// aside, and only one at least ten minutes later deletes them (`ASIDE_MS` in
/// cli/lib/installed-releases.mjs): the second, or a later start's first.
const RELEASE_CLEANUP_DELAYS: [Duration; 2] =
    [Duration::from_secs(120), Duration::from_secs(12 * 60)];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RecoveryTicket {
    authority: BackendProfile,
    incident: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Starting,
    StartupFailed(&'static str),
    Ready(Option<BackendProfile>, u64),
    Recovering(RecoveryTicket),
}

pub(crate) struct BackendCoordinatorError(pub(crate) &'static str, pub(crate) &'static str);

fn startup_error(code: &'static str) -> BackendCoordinatorError {
    BackendCoordinatorError(
        code,
        "this computer's Dure backend has not started yet; Dure keeps trying",
    )
}

/// What the worker does next for the ready backend.
pub(crate) struct Request {
    pub(crate) ticket: RecoveryTicket,
    /// A person asked for this app's own backend in place of an older one.
    /// Told why when it could not take over.
    start_current: Option<oneshot::Sender<Result<(), String>>>,
}

/// What the app knows of this computer's backend.
#[derive(Debug, Default)]
pub(crate) struct Tracked {
    phase: Phase,
    /// What is in the way of this app's own backend, as windows show it.
    pub(crate) shown: ShownPreviousBackend,
    /// How many activations and recoveries have started.
    attempts: u64,
    /// The last of them that had when what was in the way was gone. Only a
    /// later one says whether the app's own backend starts.
    pub(crate) last_attempt: u64,
    /// The next one activates this app's own backend, in a recovery too. That
    /// otherwise follows whichever backend the descriptor names, and so would
    /// start the older one that was in the way again.
    activate_next: bool,
    /// How often the backend became ready: what was seen before that is over.
    readied: u64,
}

impl Tracked {
    fn enter(&mut self, phase: Phase) {
        if matches!(phase, Phase::Ready(..)) {
            self.clear();
        }
        self.phase = phase;
    }

    /// This app's backend is ready: nothing is in its way, whatever was seen
    /// before that, and a later recovery follows it.
    fn clear(&mut self) {
        self.shown = ShownPreviousBackend::default();
        self.activate_next = false;
        self.readied += 1;
    }

    /// The number of the attempt that starts now, and whether it has to
    /// activate.
    fn begin_attempt(&mut self) -> (u64, bool) {
        self.attempts += 1;
        (self.attempts, std::mem::take(&mut self.activate_next))
    }

    /// An older backend was looked for: after failed activation `attempt`, or
    /// because a person asked. Whether an activation has to go on now.
    pub(crate) fn found(&mut self, found: Option<OlderBackend>, attempt: Option<u64>) -> bool {
        let later = self.is_later(attempt);
        let activates = self.shown.found(found, later);
        if activates {
            self.activate_next();
        }
        activates
    }

    /// The same, and nothing could be read.
    fn unread(&mut self, attempt: Option<u64>) {
        if self.is_later(attempt) {
            self.shown.activation_failed();
        }
    }

    fn is_later(&self, attempt: Option<u64>) -> bool {
        attempt.is_some_and(|attempt| attempt > self.last_attempt)
    }

    /// How an end went, and what is in the way since, when that was read.
    /// Whether an activation has to finish the replacement now.
    fn ended(&mut self, next: Option<End>, found: Option<OlderBackend>) -> bool {
        if matches!(self.phase, Phase::Ready(..)) {
            // An attempt under way made it ready before that.
            self.clear();
            return false;
        }
        let activates = self.shown.ended(next, found);
        if activates {
            self.activate_next();
        }
        activates
    }

    fn activate_next(&mut self) {
        self.activate_next = true;
        self.last_attempt = self.attempts;
    }
}

type Tell = Box<dyn Fn(&ShownPreviousBackend) + Send + Sync>;

struct Shared {
    tracked: StdMutex<Tracked>,
    /// The phase in `tracked`, for whoever waits for the backend.
    phase: watch::Sender<Phase>,
    /// Told what `tracked` shows, each time that changes.
    tell: OnceLock<Tell>,
    requests: mpsc::Sender<Request>,
    /// Ends the pause before the next attempt.
    retry: Notify,
}

#[derive(Clone)]
pub(crate) struct ManagedBackendCoordinatorHandle(Arc<Shared>);

fn coordinator_channel(phase: Phase) -> (ManagedBackendCoordinatorHandle, mpsc::Receiver<Request>) {
    let (requests, receiver) = mpsc::channel(1);
    let (publisher, _) = watch::channel(phase.clone());
    let handle = ManagedBackendCoordinatorHandle(Arc::new(Shared {
        tracked: StdMutex::new(Tracked {
            phase,
            ..Tracked::default()
        }),
        phase: publisher,
        tell: OnceLock::new(),
        requests,
        retry: Notify::new(),
    }));
    (handle, receiver)
}

impl ManagedBackendCoordinatorHandle {
    pub(crate) fn disabled() -> Self {
        coordinator_channel(Phase::Ready(None, 0)).0
    }

    #[cfg(test)]
    pub(crate) fn starting_for_test() -> Self {
        coordinator_channel(Phase::Starting).0
    }

    #[cfg(test)]
    pub(crate) async fn retried_for_test(&self) {
        self.0.retry.notified().await;
    }

    /// As an end does once what was in the way is gone; names the last attempt
    /// that had started.
    #[cfg(test)]
    fn activate_now(&self) -> u64 {
        let last = self.update(|tracked| {
            assert!(tracked.ended(Some(End::Starting), None));
            tracked.attempts
        });
        self.0.retry.notify_one();
        last
    }

    #[cfg(test)]
    fn is_ready(&self) -> bool {
        matches!(self.tracked().phase, Phase::Ready(..))
    }

    #[cfg(test)]
    pub(crate) fn backend_ready(&self) {
        self.publish(Phase::Ready(None, 0));
    }

    #[cfg(test)]
    pub(crate) fn ready_for_test(profile: BackendProfile) -> (Self, mpsc::Receiver<Request>) {
        coordinator_channel(Phase::Ready(Some(profile), 0))
    }

    #[cfg(test)]
    pub(crate) fn complete_for_test(&self, ticket: &RecoveryTicket, authority: BackendProfile) {
        self.publish(Phase::Ready(Some(authority), ticket.incident));
    }

    #[cfg(test)]
    pub(crate) fn complete_startup_for_test(&self, authority: BackendProfile) {
        self.publish(Phase::Ready(Some(authority), 0));
    }

    async fn wait_until(
        &self,
        timeout: Duration,
        classify: impl Fn(&Phase) -> Option<Result<(), BackendCoordinatorError>>,
    ) -> Result<(), BackendCoordinatorError> {
        let deadline = Instant::now() + timeout;
        let mut receiver = self.0.phase.subscribe();
        loop {
            if let Some(result) = classify(&receiver.borrow()) {
                return result;
            }
            tokio::time::timeout_at(deadline, receiver.changed())
                .await
                .map_err(|_| {
                    BackendCoordinatorError(
                        "backend_transport_recovery_timeout",
                        "managed backend recovery timed out; check the local backend configuration",
                    )
                })?
                .map_err(|_| {
                    BackendCoordinatorError(
                        "backend_transport_recovery_unavailable",
                        "managed backend recovery is unavailable",
                    )
                })?;
        }
    }

    /// Join the existing startup transition instead of racing its catalog publication.
    pub(crate) async fn wait_for_startup(&self) -> Result<(), BackendCoordinatorError> {
        let mut receiver = self.0.phase.subscribe();
        loop {
            match *receiver.borrow_and_update() {
                Phase::Starting => {}
                Phase::StartupFailed(code) => return Err(startup_error(code)),
                _ => return Ok(()),
            }
            receiver.changed().await.map_err(|_| {
                BackendCoordinatorError(
                    "backend_transport_startup_unavailable",
                    "managed backend startup is unavailable",
                )
            })?;
        }
    }

    /// Call `ready` each time the backend can be used again: once it has
    /// started, and after every recovery. Ends with the coordinator.
    pub(crate) async fn each_time_ready(&self, ready: impl Fn()) {
        let mut phases = self.0.phase.subscribe();
        while phases.changed().await.is_ok() {
            if matches!(*phases.borrow_and_update(), Phase::Ready(..)) {
                ready();
            }
        }
    }

    pub(crate) async fn wait_before_request(
        &self,
        profile: &BackendProfile,
    ) -> Result<(), BackendCoordinatorError> {
        self.wait_until(profile.deadline(), |phase| match phase {
            Phase::Starting => None,
            Phase::StartupFailed(code) => Some(Err(startup_error(code))),
            Phase::Recovering(ticket) if ticket.authority.same_profile_id(profile) => None,
            _ => Some(Ok(())),
        })
        .await
    }

    /// What windows show now.
    pub(crate) fn shown(&self) -> ShownPreviousBackend {
        self.locked().shown.clone()
    }

    #[cfg(test)]
    pub(crate) fn tracked(&self) -> MutexGuard<'_, Tracked> {
        self.locked()
    }

    /// To read it; `update` changes it.
    fn locked(&self) -> MutexGuard<'_, Tracked> {
        self.0
            .tracked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The only way the state changes. Whoever waits or shows it hears of
    /// changes in the order they were made.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut Tracked) -> T) -> T {
        let mut tracked = self.locked();
        let (phase, shown) = (tracked.phase.clone(), tracked.shown.clone());
        let result = change(&mut tracked);
        if tracked.phase != phase {
            self.0.phase.send_replace(tracked.phase.clone());
        }
        if tracked.shown != shown {
            if let Some(tell) = self.0.tell.get() {
                tell(&tracked.shown);
            }
        }
        result
    }

    /// Calls `tell` with what windows show, each time that changes.
    pub(crate) fn tell_each_change(
        &self,
        tell: impl Fn(&ShownPreviousBackend) + Send + Sync + 'static,
    ) {
        let _ = self.0.tell.set(Box::new(tell));
    }

    pub(crate) fn begin_recovery(&self, profile: &BackendProfile) -> Option<RecoveryTicket> {
        self.update(|tracked| match tracked.phase.clone() {
            Phase::Recovering(ticket) if ticket.authority.same_profile_id(profile) => Some(ticket),
            Phase::Ready(Some(authority), completed) if authority.same_profile_id(profile) => {
                self.request(tracked, authority, completed, None)
            }
            _ => None,
        })
    }

    /// Hands the worker what to do for `authority`, the ready backend. Requests
    /// wait for it as for a recovery.
    fn request(
        &self,
        tracked: &mut Tracked,
        authority: BackendProfile,
        completed: u64,
        start_current: Option<oneshot::Sender<Result<(), String>>>,
    ) -> Option<RecoveryTicket> {
        let ticket = RecoveryTicket {
            authority,
            incident: completed.saturating_add(1),
        };
        let starts_current = start_current.is_some();
        let request = Request {
            ticket: ticket.clone(),
            start_current,
        };
        self.0.requests.try_send(request).ok()?;
        tracked.enter(Phase::Recovering(ticket.clone()));
        tracked.shown.starting_current = starts_current;
        Some(ticket)
    }

    /// Puts this app's own backend in the place of the older one that is
    /// ready, or says why it could not.
    async fn start_current(&self) -> Result<(), String> {
        let (done, outcome) = oneshot::channel();
        self.update(|tracked| match tracked.phase.clone() {
            Phase::Ready(Some(authority), completed) => {
                self.request(tracked, authority, completed, Some(done))
            }
            _ => None,
        })
        .ok_or("this computer's backend is being started already")?;
        outcome
            .await
            .map_err(|_| "the backend coordinator stopped".to_string())?
    }

    /// Looks for an older backend in the way: after failed activation
    /// `attempt`, or because a person asked.
    pub(crate) async fn look(
        &self,
        attempt: Option<u64>,
        read: impl FnOnce() -> Result<Option<OlderBackend>, String> + Send + 'static,
    ) {
        let readied = {
            let tracked = self.locked();
            if tracked.shown.is_being_ended() {
                return;
            }
            tracked.readied
        };
        let found = tauri::async_runtime::spawn_blocking(read)
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
        let activates = self.update(|tracked| match found {
            // It is from before the backend became ready.
            _ if tracked.readied != readied => false,
            Ok(found) => tracked.found(found, attempt),
            Err(error) => {
                eprintln!("[previous-backend] could not be read: {error}");
                tracked.unread(attempt);
                false
            }
        });
        if activates {
            self.0.retry.notify_one();
        }
    }

    /// Ends the older backend's process, unless an end is under way. `end` runs
    /// the CLI, says each stage, and answers how it went and what is in the way
    /// since.
    pub(crate) async fn end(
        &self,
        end: impl FnOnce(&dyn Fn(End)) -> (Option<End>, Option<OlderBackend>) + Send + 'static,
    ) {
        if !self.update(|tracked| tracked.shown.begin_end()) {
            return;
        }
        let telling = self.clone();
        let (next, found) = tauri::async_runtime::spawn_blocking(move || {
            end(&|stage| telling.update(|tracked| tracked.shown.end = Some(stage)))
        })
        .await
        .unwrap_or_else(|error| {
            eprintln!("[previous-backend] ending it failed: {error}");
            (Some(End::Failed), None)
        });
        if self.update(|tracked| tracked.ended(next, found)) {
            // At once rather than after the usual pause.
            self.0.retry.notify_one();
        }
    }

    async fn pause_before_retry(&self, failures: u32) {
        let _ = tokio::time::timeout(retry_delay(failures), self.0.retry.notified()).await;
    }

    pub(crate) async fn wait_for_recovery(
        &self,
        ticket: &RecoveryTicket,
    ) -> Result<(), BackendCoordinatorError> {
        self.wait_until(RECOVERY_JOIN_TIMEOUT, |phase| match phase {
            Phase::Ready(Some(authority), completed)
                if authority.same_profile_id(&ticket.authority)
                    && *completed >= ticket.incident =>
            {
                Some(Ok(()))
            }
            Phase::Recovering(current)
                if current.authority.same_profile_id(&ticket.authority)
                    && current.incident == ticket.incident =>
            {
                None
            }
            Phase::Starting => None,
            _ => Some(Err(BackendCoordinatorError(
                "backend_transport_recovery_authority_changed",
                "the managed backend authority changed during recovery",
            ))),
        })
        .await
    }

    fn publish(&self, phase: Phase) {
        self.update(|tracked| tracked.enter(phase));
    }
}

pub(crate) struct DureBackendCoordinator {
    handle: ManagedBackendCoordinatorHandle,
    receiver: StdMutex<Option<mpsc::Receiver<Request>>>,
}

impl DureBackendCoordinator {
    pub(crate) fn new() -> Self {
        let (handle, receiver) = coordinator_channel(Phase::Starting);
        Self {
            handle,
            receiver: StdMutex::new(Some(receiver)),
        }
    }

    pub(crate) fn handle(&self) -> ManagedBackendCoordinatorHandle {
        self.handle.clone()
    }

    pub(crate) fn start(
        &self,
        resource_dir: std::path::PathBuf,
        instance: &'static crate::app_instance::AppInstance,
        on_ready: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        let receiver = self
            .receiver
            .lock()
            .map_err(|_| "Dure backend coordinator state is unavailable".to_string())?
            .take()
            .ok_or_else(|| "Dure backend coordinator was already started".to_string())?;
        tauri::async_runtime::spawn(run(
            self.handle.clone(),
            receiver,
            resource_dir,
            instance,
            on_ready,
        ));
        Ok(())
    }
}

async fn reconcile(
    expected: Option<BackendProfile>,
    resource_dir: std::path::PathBuf,
    instance: &'static crate::app_instance::AppInstance,
) -> Result<ReconciledBackendAuthority, BackendReconcileError> {
    tauri::async_runtime::spawn_blocking(move || {
        let channel = &instance.channel().name;
        if expected.is_none() {
            crate::dure_cli_install::prepare_startup_channel(channel, &resource_dir).map_err(
                |message| BackendReconcileError {
                    code: "backend_reconcile_cli_bootstrap_failed",
                    message,
                },
            )?;
        }
        let reconciled = crate::dure_cli_install::reconcile_backend_from_current_channel(
            channel,
            expected.as_ref().map(BackendProfile::id),
        )?;
        Ok(reconciled)
    })
    .await
    .unwrap_or_else(|error| {
        Err(BackendReconcileError {
            code: "backend_reconcile_task_failed",
            message: format!("Dure backend reconciliation task failed: {error}"),
        })
    })
}

fn retry_delay(failures: u32) -> Duration {
    failures.checked_sub(1).map_or(Duration::ZERO, |index| {
        Duration::from_secs(RETRY_DELAYS[(index as usize).min(RETRY_DELAYS.len() - 1)])
    })
}

/// Attempts until one succeeds. `after_failure` hears the number of each that
/// did not, once whoever waits for the backend has been told.
async fn reconcile_until<F, Fut, After, AfterFut>(
    handle: &ManagedBackendCoordinatorHandle,
    expected: Option<BackendProfile>,
    failures: &mut u32,
    mut attempt: F,
    mut after_failure: After,
) -> ReconciledBackendAuthority
where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
{
    loop {
        let (number, activate) = handle.update(Tracked::begin_attempt);
        match attempt(expected.clone().filter(|_| !activate)).await {
            Ok(reconciled) => return reconciled,
            Err(error) => {
                if expected.is_none() {
                    handle.publish(Phase::StartupFailed(error.code));
                }
                *failures = failures.saturating_add(1);
                eprintln!(
                    "dure: backend reconcile failed: {}: {}",
                    error.code, error.message
                );
                after_failure(number).await;
                handle.pause_before_retry(*failures).await;
            }
        }
    }
}

async fn prepare_and_publish_startup<F, Fut, After, AfterFut>(
    handle: &ManagedBackendCoordinatorHandle,
    failures: &mut u32,
    attempt: F,
    after_failure: After,
    on_ready: impl FnOnce(),
) where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
{
    let startup = reconcile_until(handle, None, failures, attempt, after_failure).await;
    // CLI preparation (including automatic downgrade protection) completed.
    // Publish app descriptors/hooks only now, once, off the UI setup thread.
    on_ready();
    // Requests may now observe the published channel files.
    handle.publish(Phase::Ready(startup.managed_authority, 0));
}

/// A development channel's install has hooks the cleanup does not read, and on
/// Windows it cannot tell what is in use.
fn cleans_up_releases(channel: &str) -> bool {
    cfg!(unix) && channel == "stable"
}

/// Removes the installed releases nothing uses, as each update leaves one. It
/// runs after every start, so that what one start could not read or finish,
/// the next one does. The CLI notes what it removed in the backend's logs; the
/// rest is only printed.
async fn clean_up_releases(channel: &'static str) {
    if !cleans_up_releases(channel) {
        return;
    }
    for delay in RELEASE_CLEANUP_DELAYS {
        tokio::time::sleep(delay).await;
        let said = tauri::async_runtime::spawn_blocking(move || {
            crate::dure_cli_install::remove_unused_releases(channel)
        })
        .await
        .unwrap_or_else(|error| Err(format!("the Dure release cleanup task failed: {error}")))
        .unwrap_or_else(|error| error);
        eprintln!("dure: installed releases: {said}");
    }
}

/// Puts this app's own backend in the place of `authority` when a person
/// asked for it. Otherwise, or when it could not take over, follows whichever
/// compatible backend now runs there.
async fn serve<F, Fut, After, AfterFut>(
    handle: &ManagedBackendCoordinatorHandle,
    authority: BackendProfile,
    start_current: Option<oneshot::Sender<Result<(), String>>>,
    failures: &mut u32,
    mut attempt: F,
    after_failure: After,
) -> ReconciledBackendAuthority
where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
{
    if let Some(done) = start_current {
        handle.update(Tracked::begin_attempt);
        let started = attempt(None).await;
        if started.is_err() {
            handle.update(|tracked| tracked.shown.starting_current = false);
        }
        let _ = done.send(match &started {
            Ok(_) => Ok(()),
            Err(error) => Err(error.message.clone()),
        });
        match started {
            Ok(started) => return started,
            Err(error) => eprintln!("dure: the current backend did not start: {}", error.message),
        }
    }
    reconcile_until(handle, Some(authority), failures, attempt, after_failure).await
}

/// Starts this app's own backend in place of the older one it runs on now.
#[tauri::command(async)]
pub(crate) async fn dure_backend_start_current(
    coordinator: tauri::State<'_, DureBackendCoordinator>,
) -> Result<(), String> {
    coordinator.handle.start_current().await
}

async fn run(
    handle: ManagedBackendCoordinatorHandle,
    mut receiver: mpsc::Receiver<Request>,
    resource_dir: std::path::PathBuf,
    instance: &'static crate::app_instance::AppInstance,
    on_ready: impl FnOnce() + Send + 'static,
) {
    let attempt = |expected| reconcile(expected, resource_dir.clone(), instance);
    let after_failure = |attempt| handle.look(Some(attempt), read_older_backend);
    let mut failures = 0;
    prepare_and_publish_startup(&handle, &mut failures, attempt, after_failure, on_ready).await;
    // The start has worked by now, and no request waits for the cleanup.
    tokio::spawn(clean_up_releases(&instance.channel().name));
    let mut ready_since = Instant::now();
    while let Some(request) = receiver.recv().await {
        failures = if ready_since.elapsed() >= STABLE_RESET_AFTER {
            0
        } else {
            failures.saturating_add(1)
        };
        let Request {
            ticket,
            start_current,
        } = request;
        if start_current.is_none() {
            tokio::time::sleep(retry_delay(failures)).await;
        }
        let recovered = serve(
            &handle,
            ticket.authority,
            start_current,
            &mut failures,
            attempt,
            after_failure,
        )
        .await;
        handle.publish(Phase::Ready(recovered.managed_authority, ticket.incident));
        ready_since = Instant::now();
    }
}

#[cfg(test)]
impl Default for ManagedBackendCoordinatorHandle {
    fn default() -> Self {
        Self::starting_for_test()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn failed_startup_settles_waiters_and_a_later_success_restores_readiness() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let publications = Arc::new(AtomicUsize::new(0));
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let waiting = handle.wait_for_startup();
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );

        let (failed_tx, failed_rx) = oneshot::channel();
        let (recover_tx, recover_rx) = oneshot::channel();
        let worker_handle = handle.clone();
        let published = publications.clone();
        let worker = tokio::spawn(async move {
            let mut failed_tx = Some(failed_tx);
            let mut recover_rx = Some(recover_rx);
            let mut failures = 0;
            prepare_and_publish_startup(
                &worker_handle,
                &mut failures,
                |_| {
                    let failure = failed_tx.take();
                    let recovery = if failure.is_none() {
                        recover_rx.take()
                    } else {
                        None
                    };
                    async move {
                        if let Some(failed) = failure {
                            failed.send(()).unwrap();
                            return Err(BackendReconcileError {
                                code: "backend_reconcile_cli_bootstrap_failed",
                                message: "the previous CLI cannot be activated".into(),
                            });
                        }
                        recovery.unwrap().await.unwrap();
                        Ok(ReconciledBackendAuthority {
                            managed_authority: None,
                        })
                    }
                },
                |_| async {},
                || {
                    assert!(!matches!(
                        &*worker_handle.0.phase.borrow(),
                        Phase::Ready(..)
                    ));
                    published.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await;
            failures
        });

        failed_rx.await.unwrap();
        let result = tokio::time::timeout(Duration::from_millis(100), &mut waiting)
            .await
            .expect("a reported bootstrap failure must not leave the original request pending");
        assert_eq!(
            result.expect_err("startup failed").0,
            "backend_reconcile_cli_bootstrap_failed"
        );
        let retry = tokio::time::timeout(Duration::from_millis(100), handle.wait_for_startup())
            .await
            .expect("a new request must see the current startup failure");
        assert_eq!(
            retry.expect_err("startup still failed").0,
            "backend_reconcile_cli_bootstrap_failed"
        );
        assert_eq!(
            publications.load(Ordering::SeqCst),
            0,
            "failed CLI preparation must not publish hooks or descriptors"
        );

        recover_tx.send(()).unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), worker)
                .await
                .unwrap()
                .unwrap(),
            1
        );
        assert!(handle.wait_for_startup().await.is_ok());
        assert_eq!(publications.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_the_stable_app_removes_releases() {
        assert!(!cleans_up_releases("dev-qa"));
        assert_eq!(cleans_up_releases("stable"), cfg!(unix));
    }

    fn failed() -> BackendReconcileError {
        BackendReconcileError {
            code: "backend_reconcile_failed",
            message: "an older Dure backend is still running".into(),
        }
    }

    fn local_backend(socket: &str) -> BackendProfile {
        let path = std::path::Path::new("/tmp").join(socket);
        serde_json::from_value(dure_backend_client::test_support::local_profile(&path)).unwrap()
    }

    fn reconciled(authority: &BackendProfile) -> ReconciledBackendAuthority {
        ReconciledBackendAuthority {
            managed_authority: Some(authority.clone()),
        }
    }

    /// After a few failures the pause is long; ending what was in the way
    /// cuts it short, and each failed attempt is told by its number.
    #[tokio::test]
    async fn a_retry_asked_for_starts_at_once() {
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let (tell, mut told) = mpsc::unbounded_channel();
        let worker_handle = handle.clone();
        let worker = tokio::spawn(async move {
            let mut attempts = 0;
            reconcile_until(
                &worker_handle,
                None,
                &mut 20,
                |_| {
                    attempts += 1;
                    let result = if attempts < 3 {
                        Err(failed())
                    } else {
                        Ok(ReconciledBackendAuthority {
                            managed_authority: None,
                        })
                    };
                    async move { result }
                },
                |number| {
                    tell.send(number).unwrap();
                    async {}
                },
            )
            .await
        });
        for number in 1..=2 {
            let told = tokio::time::timeout(Duration::from_secs(3), told.recv()).await;
            assert_eq!(told.expect("an attempt waited out its pause"), Some(number));
            assert_eq!(handle.activate_now(), number);
        }
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .expect("the last attempt waited out its pause")
            .unwrap();
    }

    /// A recovery follows the backend that runs. Once the older one in the way
    /// is gone, following it would start that one again.
    #[tokio::test]
    async fn a_recovery_activates_once_what_was_in_the_way_is_gone() {
        let older = local_backend("older");
        let current = local_backend("current");
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let asked = std::cell::RefCell::new(Vec::new());
        let worker = handle.clone();
        let recovered = reconcile_until(
            &handle,
            Some(older.clone()),
            &mut 20,
            |expected| {
                asked.borrow_mut().push(expected.is_none());
                let result = match expected {
                    None => Ok(reconciled(&current)),
                    Some(_) => Err(failed()),
                };
                async move { result }
            },
            |_| {
                worker.activate_now();
                async {}
            },
        )
        .await;
        assert_eq!(recovered.managed_authority.as_ref(), Some(&current));
        assert_eq!(*asked.borrow(), [false, true]);

        // A request that came too late doesn't carry over to a later recovery.
        handle.activate_now();
        handle.publish(Phase::Ready(Some(current), 1));
        assert!(!handle.tracked().activate_next);
    }

    /// Asked for this app's own backend, the worker activates it; when it
    /// can't take over, the older one that answers keeps serving.
    #[tokio::test]
    async fn the_current_backend_takes_over_or_the_older_one_keeps_serving() {
        let older = local_backend("older");
        let current = local_backend("current");
        for takes_over in [true, false] {
            let (handle, mut requests) =
                ManagedBackendCoordinatorHandle::ready_for_test(older.clone());
            let asked = handle.clone();
            let asking = tokio::spawn(async move { asked.start_current().await });
            let Request {
                ticket,
                start_current,
            } = requests.recv().await.unwrap();
            assert!(!handle.is_ready());
            assert!(handle.tracked().shown.starting_current);
            // A second press meanwhile starts nothing.
            assert!(handle.start_current().await.is_err());
            assert!(handle.tracked().shown.starting_current);
            let (older, current) = (older.clone(), current.clone());
            let looked = std::cell::Cell::new(0);
            let served = serve(
                &handle,
                ticket.authority.clone(),
                start_current,
                &mut 0,
                |expected| {
                    let result = match &expected {
                        None if takes_over => Ok(reconciled(&current)),
                        None => Err(failed()),
                        Some(_) => Ok(reconciled(&older)),
                    };
                    async move { result }
                },
                |_| {
                    looked.set(looked.get() + 1);
                    async {}
                },
            )
            .await;
            let expected = if takes_over { &current } else { &older };
            assert_eq!(served.managed_authority.as_ref(), Some(expected));
            // The older one answers, so nothing is in the way to look for.
            assert_eq!(looked.get(), 0);
            assert_eq!(asking.await.unwrap().is_ok(), takes_over);
            // Windows show it until it is over either way.
            assert_eq!(handle.tracked().shown.starting_current, takes_over);
            handle.publish(Phase::Ready(served.managed_authority, 1));
            assert!(!handle.tracked().shown.starting_current);
        }
    }

    /// What waits for a usable backend hears of every start and recovery, and
    /// of none that failed.
    #[tokio::test]
    async fn each_start_and_recovery_is_told_when_it_worked() {
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let (tell, mut told) = mpsc::unbounded_channel();
        let watched = handle.clone();
        tokio::spawn(async move {
            watched.each_time_ready(|| tell.send(()).unwrap()).await;
        });
        tokio::task::yield_now().await;

        handle.publish(Phase::StartupFailed("backend_reconcile_failed"));
        let nothing = tokio::time::timeout(Duration::from_millis(50), told.recv()).await;
        assert!(nothing.is_err(), "a failed start was told");
        for incident in 0..2 {
            handle.publish(Phase::Ready(None, incident));
            tokio::time::timeout(Duration::from_secs(3), told.recv())
                .await
                .expect("a usable backend was not told");
        }
    }
}
