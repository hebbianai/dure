//! One app-wide recovery authority; the channel-pinned CLI owns lifecycle writes.
//!
//! Its worker activates and recovers this computer's backend. What the app
//! knows of it is one state under one lock ([`Tracked`]): the phase requests
//! wait for, the older backend in the way of this app's own, and how ending
//! that one goes. Requests and windows only read what follows from it.

use std::sync::{Arc, Mutex as StdMutex, MutexGuard, OnceLock, PoisonError};

use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{Duration, Instant};

use dure_backend_client::ProfileTransport;

use crate::dure_backend_transport::BackendProfile;
use crate::dure_cli_install::previous_backend::{
    read_older_backend, BackendStart, End, OlderBackend, ShownPreviousBackend,
};
use crate::dure_cli_install::{
    BackendReconcileError, ReconciledBackendAuthority, STARTUP_ATTEMPT_ALLOWED,
};

const STABLE_RESET_AFTER: Duration = Duration::from_secs(30);
const RECOVERY_JOIN_TIMEOUT: Duration = Duration::from_secs(45);
const RETRY_DELAYS: [u64; 6] = [1, 2, 4, 8, 16, 30];
/// How long this computer's backend may take to start before the start counts
/// as failed (#4418): as long as one attempt may take. The CLI lets a new
/// backend answer for 15 s only, so on a busy computer the first attempts of a
/// good start fail and the next one finds the backend up. Attempts go on after
/// this, and one that works ends the failure.
const START_ALLOWED: Duration = STARTUP_ATTEMPT_ALLOWED;
/// After this much time starting or recovering while the local store schema
/// is still older than the current version, windows show "Updating your data"
/// instead of a generic connecting or starting indicator (#3171).
const UPDATING_DATA_AFTER: Duration = Duration::from_secs(5);
const UPDATING_DATA_POLL: Duration = Duration::from_secs(1);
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
    /// It still starts: an attempt failed, and the next one follows.
    StartRepeats(&'static str),
    /// It took longer than [`START_ALLOWED`]. Attempts go on.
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

    /// An attempt to start failed with `code`, and another follows.
    fn start_attempt_failed(&mut self, code: &'static str) {
        self.phase = match self.phase {
            Phase::StartupFailed(_) => Phase::StartupFailed(code),
            _ => Phase::StartRepeats(code),
        };
    }

    /// The start took longer than it is allowed to.
    fn give_up_start(&mut self) {
        match self.phase {
            Phase::Starting => self.phase = Phase::StartupFailed("backend_reconcile_start_timeout"),
            Phase::StartRepeats(code) => self.phase = Phase::StartupFailed(code),
            _ => {}
        }
    }

    /// What windows go by. One whose store is being upgraded still starts,
    /// however long that takes: "Updating your data" already says so.
    fn start(&self) -> BackendStart {
        match self.phase {
            Phase::Starting | Phase::StartRepeats(_) => BackendStart::Starting,
            Phase::StartupFailed(_) if self.shown.updating_data => BackendStart::Starting,
            Phase::StartupFailed(_) => BackendStart::Failed,
            Phase::Ready(..) | Phase::Recovering(_) => BackendStart::Up,
        }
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
    let mut tracked = Tracked {
        phase,
        ..Tracked::default()
    };
    tracked.shown.start = tracked.start();
    let handle = ManagedBackendCoordinatorHandle(Arc::new(Shared {
        tracked: StdMutex::new(tracked),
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

    #[cfg(all(test, unix))]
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

    #[cfg(all(test, unix))]
    pub(crate) fn start_attempt_failed_for_test(&self) {
        self.update(|tracked| tracked.start_attempt_failed("backend_reconcile_failed"));
    }

    #[cfg(all(test, unix))]
    pub(crate) fn give_up_start_for_test(&self) {
        self.update(Tracked::give_up_start);
    }

    #[cfg(all(test, unix))]
    pub(crate) fn backend_ready(&self) {
        self.publish(Phase::Ready(None, 0));
    }

    #[cfg(test)]
    pub(crate) fn ready_for_test(profile: BackendProfile) -> (Self, mpsc::Receiver<Request>) {
        coordinator_channel(Phase::Ready(Some(profile), 0))
    }

    #[cfg(all(test, unix))]
    pub(crate) fn complete_for_test(&self, ticket: &RecoveryTicket, authority: BackendProfile) {
        self.publish(Phase::Ready(Some(authority), ticket.incident));
    }

    #[cfg(all(test, unix))]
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
    /// A start whose attempts are repeated goes on; it fails once it took
    /// longer than it may.
    pub(crate) async fn wait_for_startup(&self) -> Result<(), BackendCoordinatorError> {
        self.wait_for_start(false).await
    }

    /// The same for whoever has work of its own to do as soon as one attempt
    /// failed, although the next may work.
    pub(crate) async fn wait_for_first_start_attempt(&self) -> Result<(), BackendCoordinatorError> {
        self.wait_for_start(true).await
    }

    async fn wait_for_start(&self, first_attempt: bool) -> Result<(), BackendCoordinatorError> {
        let mut receiver = self.0.phase.subscribe();
        loop {
            match *receiver.borrow_and_update() {
                Phase::StartRepeats(code) if first_attempt => return Err(startup_error(code)),
                Phase::Starting | Phase::StartRepeats(_) => {}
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

    /// Call `usable` each time the backend can be used, now too if it can:
    /// with its profile once it is ready (none for a backend the app does not
    /// manage), and with none once an attempt to start it failed. Ends with
    /// the coordinator.
    pub(crate) async fn each_time_usable(&self, usable: impl Fn(Option<&BackendProfile>)) {
        let mut phases = self.0.phase.subscribe();
        loop {
            let now = match &*phases.borrow_and_update() {
                Phase::Ready(profile, _) => Some(profile.clone()),
                Phase::StartRepeats(_) | Phase::StartupFailed(_) => Some(None),
                Phase::Starting | Phase::Recovering(_) => None,
            };
            if let Some(profile) = now {
                usable(profile.as_ref());
            }
            if phases.changed().await.is_err() {
                return;
            }
        }
    }

    pub(crate) async fn wait_before_request(
        &self,
        profile: &BackendProfile,
    ) -> Result<(), BackendCoordinatorError> {
        // Nothing here starts or recovers a server.
        if matches!(profile.transport, ProfileTransport::Ssh { .. }) {
            return Ok(());
        }
        self.wait_until(profile.deadline(), |phase| match phase {
            Phase::Starting | Phase::StartRepeats(_) => None,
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
        tracked.shown.start = tracked.start();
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
            Phase::Starting | Phase::StartRepeats(_) => None,
            _ => Some(Err(BackendCoordinatorError(
                "backend_transport_recovery_authority_changed",
                "the managed backend authority changed during recovery",
            ))),
        })
        .await
    }

    /// The backend that took the place of the ready one, whose app was gone. A
    /// recovery that is under way finds it by itself.
    fn follow(&self, successor: BackendProfile) {
        self.update(|tracked| match tracked.phase.clone() {
            Phase::Ready(Some(current), completed)
                if current != successor && current.same_profile_id(&successor) =>
            {
                tracked.enter(Phase::Ready(Some(successor), completed));
            }
            _ => {}
        });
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
            #[cfg(target_os = "macos")]
            crate::session_starter::ensure_installed_for_channel(channel, &resource_dir);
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
                    handle.update(|tracked| tracked.start_attempt_failed(error.code));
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

#[derive(Clone, Copy)]
struct UpgradeWatchTiming {
    after: Duration,
    poll: Duration,
}

impl Default for UpgradeWatchTiming {
    fn default() -> Self {
        Self {
            after: UPDATING_DATA_AFTER,
            poll: UPDATING_DATA_POLL,
        }
    }
}

/// Aborts a watcher of a start or recovery once that ends.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Says that the start failed once it took longer than `allowed`. The attempts
/// go on, and the first that works makes the backend ready all the same.
fn give_up_start_after(handle: &ManagedBackendCoordinatorHandle, allowed: Duration) -> AbortOnDrop {
    let handle = handle.clone();
    AbortOnDrop(tokio::spawn(async move {
        tokio::time::sleep(allowed).await;
        handle.update(Tracked::give_up_start);
    }))
}

async fn local_store_needs_upgrade() -> bool {
    let Ok((app_root, _)) = crate::app_home::app_root_resolution() else {
        return false;
    };
    dure_app_sqlite::SqliteDomainStore::needs_schema_upgrade(
        app_root.join("backend").join("application-state.sqlite3"),
    )
    .await
}

/// Watches the local store while startup or recovery is in progress. Once the
/// operation has lasted past `timing.after` and the store still has an older
/// schema version, sets `shown.updating_data` through the coordinator's single
/// state lock and keeps it across readiness retries until the store finishes
/// upgrading or the backend becomes ready.
fn watch_store_upgrade<Probe, ProbeFut>(
    handle: &ManagedBackendCoordinatorHandle,
    timing: UpgradeWatchTiming,
    mut needs_upgrade: Probe,
) -> AbortOnDrop
where
    Probe: FnMut() -> ProbeFut + Send + 'static,
    ProbeFut: std::future::Future<Output = bool> + Send,
{
    let handle = handle.clone();
    AbortOnDrop(tokio::spawn(async move {
        tokio::time::sleep(timing.after).await;
        loop {
            let upgrading = needs_upgrade().await;
            let keep_watching = handle.update(|tracked| {
                if matches!(tracked.phase, Phase::Ready(..)) {
                    return false;
                }
                tracked.shown.updating_data =
                    upgrading && !tracked.shown.older_backend_blocks_startup();
                true
            });
            if !keep_watching {
                break;
            }
            tokio::time::sleep(timing.poll).await;
        }
    }))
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
    prepare_and_publish_startup_with_upgrade_watch(
        handle,
        failures,
        attempt,
        after_failure,
        on_ready,
        UpgradeWatchTiming::default(),
        local_store_needs_upgrade,
    )
    .await;
}

async fn prepare_and_publish_startup_with_upgrade_watch<F, Fut, After, AfterFut, Probe, ProbeFut>(
    handle: &ManagedBackendCoordinatorHandle,
    failures: &mut u32,
    attempt: F,
    after_failure: After,
    on_ready: impl FnOnce(),
    timing: UpgradeWatchTiming,
    needs_upgrade: Probe,
) where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
    Probe: FnMut() -> ProbeFut + Send + 'static,
    ProbeFut: std::future::Future<Output = bool> + Send,
{
    let startup = {
        let _watching = watch_store_upgrade(handle, timing, needs_upgrade);
        reconcile_until(handle, None, failures, attempt, after_failure).await
    };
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

/// Replaces a backend that an earlier app process left on macOS (#4060) or that
/// runs at a lowered priority on macOS or Linux (#4860). The app is open by
/// then and works with that one until the new one is ready, so nobody waits for
/// it to start. When it fails, the old one goes on.
async fn replace_backend_of_a_gone_app(
    handle: ManagedBackendCoordinatorHandle,
    channel: &'static str,
) {
    let replaced = tauri::async_runtime::spawn_blocking(move || {
        crate::dure_cli_install::replace_backend_of_a_gone_app(channel)
    })
    .await;
    match replaced {
        Ok(Ok(ready)) => {
            if let Some(successor) = ready.managed_authority {
                handle.follow(successor);
            }
        }
        Ok(Err(error)) => eprintln!(
            "dure: the backend of an earlier app was not replaced: {}: {}",
            error.code, error.message
        ),
        Err(error) => eprintln!("dure: replacing the backend of an earlier app failed: {error}"),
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
    attempt: F,
    after_failure: After,
) -> ReconciledBackendAuthority
where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
{
    serve_with_upgrade_watch(
        handle,
        authority,
        start_current,
        failures,
        attempt,
        after_failure,
        UpgradeWatchTiming::default(),
        local_store_needs_upgrade,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn serve_with_upgrade_watch<F, Fut, After, AfterFut, Probe, ProbeFut>(
    handle: &ManagedBackendCoordinatorHandle,
    authority: BackendProfile,
    start_current: Option<oneshot::Sender<Result<(), String>>>,
    failures: &mut u32,
    mut attempt: F,
    after_failure: After,
    timing: UpgradeWatchTiming,
    needs_upgrade: Probe,
) -> ReconciledBackendAuthority
where
    F: FnMut(Option<BackendProfile>) -> Fut,
    Fut: std::future::Future<Output = Result<ReconciledBackendAuthority, BackendReconcileError>>,
    After: FnMut(u64) -> AfterFut,
    AfterFut: std::future::Future<Output = ()>,
    Probe: FnMut() -> ProbeFut + Send + 'static,
    ProbeFut: std::future::Future<Output = bool> + Send,
{
    let _watching = watch_store_upgrade(handle, timing, needs_upgrade);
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
    let giving_up = give_up_start_after(&handle, START_ALLOWED);
    prepare_and_publish_startup(&handle, &mut failures, attempt, after_failure, on_ready).await;
    drop(giving_up);
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        tokio::spawn(replace_backend_of_a_gone_app(
            handle.clone(),
            &instance.channel().name,
        ));
    }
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
    async fn a_repeated_attempt_still_starts_a_given_up_start_settles_waiters_and_a_later_success_restores_readiness(
    ) {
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
        let first = tokio::time::timeout(
            Duration::from_secs(3),
            handle.wait_for_first_start_attempt(),
        )
        .await
        .expect("who asks for the first attempt hears that it failed");
        assert_eq!(
            first.expect_err("the first attempt failed").0,
            "backend_reconcile_cli_bootstrap_failed"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut waiting)
                .await
                .is_err(),
            "a request must join the next attempt, not fail with the first"
        );
        assert_eq!(handle.shown().start, BackendStart::Starting);

        let _giving_up = give_up_start_after(&handle, Duration::ZERO);
        let result = tokio::time::timeout(Duration::from_secs(3), &mut waiting)
            .await
            .expect("a given-up start must not leave the original request pending");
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
        assert_eq!(handle.shown().start, BackendStart::Up);
        assert_eq!(publications.load(Ordering::SeqCst), 1);
    }

    /// The start of #4418: the CLI lets a new backend answer for 15 s, and on
    /// that Mac it took 28 s. The attempts that failed meanwhile are no
    /// failure to anybody who only wants the backend.
    #[test]
    fn a_start_is_allowed_longer_than_the_slow_one_that_was_reported() {
        assert!(START_ALLOWED > Duration::from_secs(37));
    }

    /// Windows hear whether the backend starts, is up or failed to start, each
    /// change once, whatever the attempts do meanwhile.
    #[tokio::test]
    async fn windows_are_told_each_change_of_the_start_once() {
        let backend = local_backend("told-start");
        for given_up in [false, true] {
            let (handle, _requests) = coordinator_channel(Phase::Starting);
            assert_eq!(handle.shown().start, BackendStart::Starting);
            let (tell, mut told) = mpsc::unbounded_channel();
            handle.tell_each_change(move |shown| {
                let _ = tell.send(shown.start);
            });
            for code in [
                "backend_reconcile_failed",
                "backend_reconcile_process_failed",
            ] {
                handle.update(|tracked| tracked.start_attempt_failed(code));
            }
            assert!(told.try_recv().is_err(), "a repeated attempt still starts");
            if given_up {
                handle.update(Tracked::give_up_start);
                assert_eq!(told.try_recv(), Ok(BackendStart::Failed));
                // The attempts go on, and fail for another reason.
                handle.update(|tracked| tracked.start_attempt_failed("backend_reconcile_failed"));
                assert!(told.try_recv().is_err(), "the failure was told already");
            }
            handle.publish(Phase::Ready(Some(backend.clone()), 0));
            assert_eq!(told.try_recv(), Ok(BackendStart::Up));
            // It is up: a late give-up is over, and a recovery is no start.
            handle.update(Tracked::give_up_start);
            assert!(handle.begin_recovery(&backend).is_some());
            assert!(told.try_recv().is_err());
            assert!(handle.wait_for_startup().await.is_ok());
        }
    }

    /// A store that is being upgraded takes as long as it takes: windows say
    /// so and show no failure beside it. Once that is not why, they show it.
    #[test]
    fn a_start_that_upgrades_the_store_does_not_look_failed() {
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        handle.update(|tracked| tracked.shown.updating_data = true);
        handle.update(Tracked::give_up_start);
        assert_eq!(handle.shown().start, BackendStart::Starting);
        handle.update(|tracked| tracked.shown.updating_data = false);
        assert_eq!(handle.shown().start, BackendStart::Failed);
    }

    #[test]
    fn the_app_follows_the_backend_that_replaced_the_ready_one() {
        let (old, new) = (local_backend("old.sock"), local_backend("new.sock"));
        let (handle, _requests) = coordinator_channel(Phase::Ready(Some(old.clone()), 3));
        handle.follow(new.clone());
        assert_eq!(handle.tracked().phase, Phase::Ready(Some(new.clone()), 3));

        // A recovery under way answers for itself.
        let ticket = handle.begin_recovery(&new).unwrap();
        handle.follow(old);
        assert_eq!(handle.tracked().phase, Phase::Recovering(ticket));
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
        let folder = if cfg!(windows) { r"\\.\pipe" } else { "/tmp" };
        let path = std::path::Path::new(folder).join(socket);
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

    #[tokio::test]
    async fn fast_startup_does_not_announce_updating_data() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let probes = Arc::new(AtomicUsize::new(0));
        let (tell, mut told) = mpsc::unbounded_channel();
        handle.tell_each_change(move |shown| {
            let _ = tell.send(shown.updating_data);
        });
        let probe_count = probes.clone();
        let mut failures = 0;
        prepare_and_publish_startup_with_upgrade_watch(
            &handle,
            &mut failures,
            |_| async {
                Ok(ReconciledBackendAuthority {
                    managed_authority: None,
                })
            },
            |_| async {},
            || {},
            UpgradeWatchTiming {
                after: Duration::from_secs(5),
                poll: Duration::from_millis(20),
            },
            move || {
                probe_count.fetch_add(1, Ordering::SeqCst);
                async { true }
            },
        )
        .await;
        assert!(!handle.tracked().shown.updating_data);
        assert_eq!(probes.load(Ordering::SeqCst), 0);
        // Only that it is up.
        assert_eq!(told.try_recv(), Ok(false));
        assert!(told.try_recv().is_err());
    }

    #[tokio::test]
    async fn slow_store_upgrade_sets_updating_data_retains_it_across_retries_and_clears_on_ready() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let upgrading = Arc::new(AtomicBool::new(true));
        let (tell, mut told) = mpsc::unbounded_channel();
        handle.tell_each_change(move |shown| {
            let _ = tell.send(shown.updating_data);
        });

        let (attempt1_gate_tx, attempt1_gate_rx) = oneshot::channel::<()>();
        let (attempt2_started_tx, attempt2_started_rx) = oneshot::channel::<()>();
        let (attempt2_gate_tx, attempt2_gate_rx) = oneshot::channel::<()>();

        let worker_handle = handle.clone();
        let worker_upgrading = upgrading.clone();
        let worker = tokio::spawn(async move {
            let mut attempt1_gate_rx = Some(attempt1_gate_rx);
            let mut attempt2_started_tx = Some(attempt2_started_tx);
            let mut attempt2_gate_rx = Some(attempt2_gate_rx);
            let mut failures = 0;
            let look_handle = worker_handle.clone();
            prepare_and_publish_startup_with_upgrade_watch(
                &worker_handle,
                &mut failures,
                |_| {
                    let first = attempt1_gate_rx.take();
                    let second_started = if first.is_none() {
                        attempt2_started_tx.take()
                    } else {
                        None
                    };
                    let second_gate = if first.is_none() {
                        attempt2_gate_rx.take()
                    } else {
                        None
                    };
                    async move {
                        if let Some(gate) = first {
                            gate.await.unwrap();
                            return Err(BackendReconcileError {
                                code: "backend_reconcile_failed",
                                message: "timed out waiting for backend readiness".into(),
                            });
                        }
                        if let Some(started) = second_started {
                            let _ = started.send(());
                        }
                        if let Some(gate) = second_gate {
                            gate.await.unwrap();
                        }
                        Ok(ReconciledBackendAuthority {
                            managed_authority: None,
                        })
                    }
                },
                |attempt| {
                    let look_handle = look_handle.clone();
                    async move {
                        // Simulates CLI's `dure backend previous` after the 15s readiness timeout.
                        look_handle.look(Some(attempt), || Ok(None)).await;
                        // Skip the retry backoff sleep in the test once we observed the failure.
                        look_handle.0.retry.notify_one();
                    }
                },
                || {},
                UpgradeWatchTiming {
                    after: Duration::from_millis(25),
                    poll: Duration::from_millis(15),
                },
                move || {
                    let still_upgrading = worker_upgrading.load(Ordering::SeqCst);
                    async move { still_upgrading }
                },
            )
            .await;
        });

        // After the threshold, windows hear updatingData = true.
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), told.recv())
                .await
                .expect("watcher should announce updating_data"),
            Some(true)
        );

        // Attempt 1 fails (like the CLI's 15-second readiness timeout), runs
        // after_failure, and retries as Attempt 2. updating_data must stay true
        // with no flicker across the retry.
        attempt1_gate_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), attempt2_started_rx)
            .await
            .expect("attempt 2 should start after readiness timeout")
            .unwrap();
        assert!(handle.tracked().shown.updating_data);
        assert!(
            told.try_recv().is_err(),
            "updating_data must remain steady across readiness retries"
        );

        // Migration commits and Attempt 2 succeeds -> Ready clears updating_data.
        upgrading.store(false, Ordering::SeqCst);
        attempt2_gate_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .expect("startup should complete")
            .unwrap();
        assert!(!handle.tracked().shown.updating_data);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), told.recv())
                .await
                .expect("ready should clear updating_data"),
            Some(false)
        );
    }

    #[tokio::test]
    async fn slow_startup_without_schema_upgrade_never_sets_updating_data() {
        let (handle, _requests) = coordinator_channel(Phase::Starting);
        let (gate_tx, gate_rx) = oneshot::channel::<()>();
        let (probed_tx, probed_rx) = oneshot::channel::<()>();
        let worker_handle = handle.clone();
        let worker = tokio::spawn(async move {
            let mut gate_rx = Some(gate_rx);
            let mut probed_tx = Some(probed_tx);
            let mut failures = 0;
            prepare_and_publish_startup_with_upgrade_watch(
                &worker_handle,
                &mut failures,
                |_| {
                    let gate = gate_rx.take();
                    async move {
                        if let Some(gate) = gate {
                            gate.await.unwrap();
                        }
                        Ok(ReconciledBackendAuthority {
                            managed_authority: None,
                        })
                    }
                },
                |_| async {},
                || {},
                UpgradeWatchTiming {
                    after: Duration::from_millis(20),
                    poll: Duration::from_millis(15),
                },
                move || {
                    if let Some(probed) = probed_tx.take() {
                        let _ = probed.send(());
                    }
                    async { false }
                },
            )
            .await;
        });

        tokio::time::timeout(Duration::from_secs(3), probed_rx)
            .await
            .expect("watcher should probe the store after threshold")
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.tracked().shown.updating_data);

        gate_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(!handle.tracked().shown.updating_data);
    }

    #[tokio::test]
    async fn start_current_with_slow_store_upgrade_sets_updating_data_and_clears_on_ready() {
        let older = local_backend("older-upgrade");
        let current = local_backend("current-upgrade");
        let (handle, mut requests) = ManagedBackendCoordinatorHandle::ready_for_test(older);
        let (tell, mut told) = mpsc::unbounded_channel();
        handle.tell_each_change(move |shown| {
            let _ = tell.send((shown.starting_current, shown.updating_data));
        });

        let asked = handle.clone();
        let asking = tokio::spawn(async move { asked.start_current().await });
        let Request {
            ticket,
            start_current,
        } = requests.recv().await.unwrap();
        assert_eq!(told.recv().await, Some((true, false)));

        let (gate_tx, gate_rx) = oneshot::channel::<()>();
        let serve_handle = handle.clone();
        let current_profile = current.clone();
        let serving = tokio::spawn(async move {
            let mut gate_rx = Some(gate_rx);
            let mut failures = 0;
            serve_with_upgrade_watch(
                &serve_handle,
                ticket.authority,
                start_current,
                &mut failures,
                |_| {
                    let gate = gate_rx.take();
                    let current_profile = current_profile.clone();
                    async move {
                        if let Some(gate) = gate {
                            gate.await.unwrap();
                        }
                        Ok(reconciled(&current_profile))
                    }
                },
                |_| async {},
                UpgradeWatchTiming {
                    after: Duration::from_millis(25),
                    poll: Duration::from_millis(15),
                },
                || async { true },
            )
            .await
        });

        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), told.recv())
                .await
                .expect("slow start_current upgrade should set updating_data"),
            Some((true, true))
        );

        gate_tx.send(()).unwrap();
        let served = tokio::time::timeout(Duration::from_secs(3), serving)
            .await
            .unwrap()
            .unwrap();
        assert!(asking.await.unwrap().is_ok());
        handle.publish(Phase::Ready(served.managed_authority, 1));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), told.recv())
                .await
                .expect("ready should clear both flags"),
            Some((false, false))
        );
    }
}
