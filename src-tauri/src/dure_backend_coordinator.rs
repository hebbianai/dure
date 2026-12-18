//! One app-wide recovery authority; the channel-pinned CLI owns lifecycle writes.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{Duration, Instant};

use crate::dure_backend_transport::BackendProfile;
use crate::dure_cli_install::previous_backend::PreviousBackend;
use crate::dure_cli_install::{BackendReconcileError, ReconciledBackendAuthority};

const STABLE_RESET_AFTER: Duration = Duration::from_secs(30);
const RECOVERY_JOIN_TIMEOUT: Duration = Duration::from_secs(45);
const RETRY_DELAYS: [u64; 6] = [1, 2, 4, 8, 16, 30];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RecoveryTicket {
    authority: BackendProfile,
    incident: u64,
}

#[derive(Clone, Debug)]
enum Phase {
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

struct Shared {
    transition: StdMutex<()>,
    phase: watch::Sender<Phase>,
    requests: mpsc::Sender<Request>,
    /// How many activations and recoveries have started.
    attempts: AtomicU64,
    /// Ends the pause before the next attempt.
    retry: Notify,
    /// The next attempt activates this app's own backend, in a recovery too.
    activate_next: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct ManagedBackendCoordinatorHandle(Arc<Shared>);

fn coordinator_channel(phase: Phase) -> (ManagedBackendCoordinatorHandle, mpsc::Receiver<Request>) {
    let (requests, receiver) = mpsc::channel(1);
    let (publisher, _) = watch::channel(phase);
    let handle = ManagedBackendCoordinatorHandle(Arc::new(Shared {
        transition: StdMutex::new(()),
        phase: publisher,
        requests,
        attempts: AtomicU64::new(0),
        retry: Notify::new(),
        activate_next: AtomicBool::new(false),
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

    pub(crate) fn begin_recovery(&self, profile: &BackendProfile) -> Option<RecoveryTicket> {
        let _transition = self.0.transition.lock().ok()?;
        let phase = self.0.phase.borrow().clone();
        match phase {
            Phase::Recovering(ticket) if ticket.authority.same_profile_id(profile) => Some(ticket),
            Phase::Ready(Some(authority), completed) if authority.same_profile_id(profile) => {
                self.request(authority, completed, None)
            }
            _ => None,
        }
    }

    /// Hands the worker what to do for `authority`, the ready backend, under
    /// the transition lock. Requests wait for it as for a recovery.
    fn request(
        &self,
        authority: BackendProfile,
        completed: u64,
        start_current: Option<oneshot::Sender<Result<(), String>>>,
    ) -> Option<RecoveryTicket> {
        let ticket = RecoveryTicket {
            authority,
            incident: completed.saturating_add(1),
        };
        self.0.phase.send_replace(Phase::Recovering(ticket.clone()));
        let request = Request {
            ticket: ticket.clone(),
            start_current,
        };
        if self.0.requests.try_send(request).is_ok() {
            Some(ticket)
        } else {
            self.0
                .phase
                .send_replace(Phase::Ready(Some(ticket.authority), completed));
            None
        }
    }

    /// Puts this app's own backend in the place of the older one that is
    /// ready, or says why it could not.
    async fn start_current(&self) -> Result<(), String> {
        let (done, outcome) = oneshot::channel();
        {
            let _transition = self
                .0
                .transition
                .lock()
                .map_err(|_| "the backend coordinator is unavailable")?;
            let Phase::Ready(Some(authority), completed) = self.0.phase.borrow().clone() else {
                return Err("this computer's backend is being started already".into());
            };
            self.request(authority, completed, Some(done))
                .ok_or("this computer's backend is being started already")?;
        }
        outcome
            .await
            .map_err(|_| "the backend coordinator stopped".to_string())?
    }

    fn next_attempt(&self) -> u64 {
        self.0.attempts.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// What was in the way of this app's own backend is gone: activates it now
    /// instead of after the pause, and names the last attempt that may have
    /// started before this. A recovery would follow whichever backend the
    /// descriptor names, and so start the older one again.
    pub(crate) fn activate_now(&self) -> u64 {
        self.0.activate_next.store(true, Ordering::SeqCst);
        let last = self.0.attempts.load(Ordering::SeqCst);
        self.0.retry.notify_one();
        last
    }

    pub(crate) fn is_ready(&self) -> bool {
        matches!(*self.0.phase.borrow(), Phase::Ready(..))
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
        if let Ok(_transition) = self.0.transition.lock() {
            if matches!(phase, Phase::Ready(..)) {
                // It is in place; a later recovery follows it.
                self.0.activate_next.store(false, Ordering::SeqCst);
            }
            self.0.phase.send_replace(phase);
        }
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
        previous: PreviousBackend,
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
            previous,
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
        let number = handle.next_attempt();
        let activate = handle.0.activate_next.swap(false, Ordering::SeqCst);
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
        handle.next_attempt();
        let started = attempt(None).await;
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
    previous: tauri::State<'_, PreviousBackend>,
) -> Result<(), String> {
    previous
        .while_starting_current(coordinator.handle.start_current())
        .await
}

async fn run(
    handle: ManagedBackendCoordinatorHandle,
    mut receiver: mpsc::Receiver<Request>,
    resource_dir: std::path::PathBuf,
    instance: &'static crate::app_instance::AppInstance,
    previous: PreviousBackend,
    on_ready: impl FnOnce() + Send + 'static,
) {
    let attempt = |expected| reconcile(expected, resource_dir.clone(), instance);
    let after_failure = |attempt| {
        let previous = previous.clone();
        async move { previous.activation_failed(attempt).await }
    };
    let mut failures = 0;
    prepare_and_publish_startup(&handle, &mut failures, attempt, after_failure, on_ready).await;
    previous.backend_ready();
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
        previous.backend_ready();
        ready_since = Instant::now();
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
        assert!(!handle.0.activate_next.load(Ordering::SeqCst));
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
            // A second press meanwhile starts nothing.
            assert!(handle.start_current().await.is_err());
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
