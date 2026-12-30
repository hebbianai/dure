//! One blocking hmux-client reader per exact local Host. Its only output is
//! a nudge. The pass still owns every reading, including the one after attach.

use std::path::PathBuf;
use std::time::SystemTime;

use hmux_client::{
    ClientError, ConnectionInterrupt, ConnectionOptions, FrameBody, LocalSessionCatalog,
    SessionFence, SessionSelector,
};
use hmux_session_protocol::{
    AGENT_RUNTIME_STATE_ONLY_CAPABILITY, PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::*;
use crate::agent_runtime_native_io::authority_fence;

// One sleeping thread and one connection (three descriptors on Unix). Count
// opening and retiring readers too, even if discovery or a handshake stalls.
const LIMIT: usize = 100;
const RESYNC: Duration = Duration::from_secs(300);
// No heartbeat. Allow two resync windows so one lost or late probe
// cannot tear down a quiet stream just as the next check falls due.
const SILENCE: Duration = Duration::from_secs(2 * RESYNC.as_secs());

pub(super) struct Subscriptions {
    pub(super) nudges: Option<Nudges>,
    slots: Vec<Slot>,
    capacity: Arc<Semaphore>,
    last_pass: Option<SystemTime>,
}

impl Default for Subscriptions {
    fn default() -> Self {
        Self {
            nudges: None,
            slots: Vec::new(),
            capacity: Arc::new(Semaphore::new(LIMIT)),
            last_pass: None,
        }
    }
}

struct Slot {
    fence: SessionFence,
    signal: Arc<Signal>,
    last: Option<Cached>,
    retry: bool,
}

struct Cached {
    authority: AgentCheckpointBindingAuthorityV1,
    receipt: ProbeReceipt,
    at: Instant,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.signal.state();
        state.closed = true;
        if let Some(interrupt) = state.interrupt.take() {
            interrupt.interrupt();
        }
    }
}

impl Subscriptions {
    pub(super) fn clear(&mut self) {
        self.slots.clear();
    }

    /// The sessions with a nudge that waits.
    pub(super) fn queued(&self) -> BTreeSet<String> {
        self.nudges.as_ref().map(Nudges::queued).unwrap_or_default()
    }

    pub(super) fn reconcile(
        &mut self,
        state: &ServiceState,
        targets: &[Target],
        queued: &BTreeSet<String>,
    ) {
        let Some(nudges) = self.nudges.clone() else {
            return;
        };
        if !state.is_mutation_authority() {
            self.clear();
            return;
        }
        // Monotonic clocks can pause in suspend. After a gap (or a clock
        // rollback), check even an apparently healthy quiet connection.
        if self
            .last_pass
            .replace(SystemTime::now())
            .is_some_and(|last| {
                last.elapsed()
                    .map_or(true, |elapsed| elapsed > PASS_INTERVAL * 2)
            })
        {
            for slot in &mut self.slots {
                slot.last = None;
            }
        }
        let wanted = targets
            .iter()
            .filter_map(|t| authority_fence(&t.authority).ok())
            .collect();
        let attempts = self.due(wanted);
        nudges.retain_listed(targets, queued);
        for attempt in attempts {
            let root = state.hmux_identity.discovery_root.clone();
            let nudges = nudges.clone();
            let signal = attempt.signal.clone();
            if std::thread::Builder::new()
                .name("host-state".into())
                .spawn(move || attempt.run(root, nudges))
                .is_err()
            {
                signal.failed(None);
            }
        }
    }

    // Retain existing observers first. Rotation of the probe order must
    // never churn healthy connections when the machine is at capacity.
    fn due(&mut self, wanted: Vec<SessionFence>) -> Vec<Attempt> {
        self.slots.retain(|slot| wanted.contains(&slot.fence));
        for fence in wanted {
            if !self.slots.iter().any(|slot| slot.fence == fence) {
                let signal = Arc::new(Signal::default());
                signal.state().retry_at = Some(Instant::now());
                self.slots.push(Slot {
                    fence,
                    signal,
                    last: None,
                    retry: false,
                });
            }
        }
        let mut attempts = Vec::new();
        for slot in &self.slots {
            let mut state = slot.signal.state();
            if state.retry_at.is_some_and(|at| at <= Instant::now()) {
                let Ok(permit) = self.capacity.clone().try_acquire_owned() else {
                    break;
                };
                state.retry_at = None;
                attempts.push(Attempt {
                    fence: slot.fence.clone(),
                    signal: slot.signal.clone(),
                    _permit: permit,
                });
            }
        }
        attempts
    }

    fn slot(&mut self, target: &Target) -> Option<&mut Slot> {
        let fence = authority_fence(&target.authority).ok()?;
        self.slots.iter_mut().find(|s| s.fence == fence)
    }

    // An ordinary quick read is for a working agent with no live stream.
    // A healthy stream only needs this tick to retry a missed nudge.
    pub(super) fn quick_read(&self, target: &Target) -> Option<Between> {
        if let Ok(fence) = authority_fence(&target.authority)
            && let Some(slot) = self.slots.iter().find(|s| s.fence == fence)
            && slot.signal.state().healthy
        {
            return slot.retry.then_some(Between::Nudged);
        }
        Some(Between::Quick)
    }

    pub(super) fn gone(&mut self, target: &Target) {
        if let Some(slot) = self.slot(target) {
            slot.retry = false;
        }
    }

    // A healthy stream may never send the missed change again. A broken
    // stream already polls working agents, so leave the rest for the next
    // listed pass even if a stale Host record survives a reboot.
    pub(super) fn restore_missed(&mut self, target: &Target) -> bool {
        let Some(slot) = self.slot(target).filter(|slot| slot.retry) else {
            return false;
        };
        let mut state = slot.signal.state();
        state.changed = true;
        slot.retry = state.healthy;
        slot.retry
    }

    pub(super) fn changes(&self) -> BTreeSet<String> {
        self.slots
            .iter()
            .filter(|s| s.signal.state().changed)
            .map(|s| s.fence.session_id.clone())
            .collect()
    }

    // Only a listed pass can replay. A nudge always asks the exact Host.
    // Clear the flag BEFORE I/O: a frame racing the probe invalidates its
    // result for the next pass, even if the queue is already full.
    pub(super) fn prepare(
        &mut self,
        target: &Target,
        listed: bool,
    ) -> (Option<ProbeReceipt>, bool) {
        let Some(slot) = self.slot(target) else {
            return (None, false);
        };
        let mut state = slot.signal.state();
        let changed = std::mem::take(&mut state.changed);
        if !changed
            && listed
            && state.healthy
            && state.identity
            && let Some(last) = &slot.last
            && last.authority == target.authority
            // Leave room for the next tick. A seed can arrive just after a
            // pass, so waiting until the age reaches five minutes can add
            // almost a whole interval to the maximum.
            && last.at.elapsed() < RESYNC - PASS_INTERVAL
        {
            return (Some(last.receipt.clone()), false);
        }
        slot.last = None;
        // Only a real reading clears this, including when the query fails
        // before it can return any receipts. Older Hosts keep their pace.
        slot.retry = changed || state.healthy;
        (None, changed)
    }

    pub(super) fn remember(&mut self, target: &Target, receipt: &ProbeReceipt, cacheable: bool) {
        let Some(slot) = self.slot(target) else {
            return;
        };
        slot.retry = false;
        let mut state = slot.signal.state();
        state.last_probe = Some(Instant::now());
        if cacheable && state.healthy && state.identity && !state.changed {
            slot.last = Some(Cached {
                authority: target.authority.clone(),
                receipt: receipt.clone(),
                at: Instant::now(),
            });
        }
    }
}

struct Attempt {
    fence: SessionFence,
    signal: Arc<Signal>,
    _permit: OwnedSemaphorePermit,
}

impl Attempt {
    fn run(self, root: PathBuf, nudges: Nudges) {
        let id = &self.fence.session_id;
        let selector = SessionSelector::new(id, Some(self.fence.workspace_id.clone()));
        let Ok(session) = LocalSessionCatalog::new(root).open(&selector) else {
            self.signal.failed(None);
            return;
        };
        let descriptor = session.descriptor();
        if !descriptor.matches_fence(&self.fence) {
            self.signal.failed(None);
            return;
        }
        // Capabilities are fixed for this generation. Old Hosts need no
        // further discovery and no attach attempts.
        if !descriptor.lists_capability(AGENT_RUNTIME_STATE_ONLY_CAPABILITY)
            || self.signal.state().closed
        {
            return;
        }
        let options = ConnectionOptions::runtime_state_only()
            .with_optional_capabilities(&[
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            ])
            .with_handshake_deadline(std::time::Instant::now() + PROBE_BUDGET);
        let Ok(mut connection) = session.connect_with_options(options) else {
            self.signal.failed(Some((&nudges, id)));
            return;
        };
        let Ok(interrupt) = connection.interrupt_handle() else {
            self.signal.failed(Some((&nudges, id)));
            return;
        };
        {
            let mut state = self.signal.state();
            if state.closed {
                return;
            }
            state.interrupt = Some(interrupt);
            state.identity = connection.supports(PROVIDER_CONVERSATION_IDENTITY_CAPABILITY);
        }
        connection.set_completion_timeout(Some(PROBE_BUDGET));
        self.signal.listen(id, &nudges, |timeout| {
            connection.set_read_timeout(Some(timeout))?;
            connection.read_body()
        });
    }
}

#[derive(Default)]
struct Signal(Mutex<Status>);

#[derive(Default)]
struct Status {
    interrupt: Option<ConnectionInterrupt>,
    closed: bool,
    healthy: bool,
    identity: bool,
    changed: bool,
    last_probe: Option<Instant>,
    retry_at: Option<Instant>,
    delay: Duration,
}

impl Signal {
    fn state(&self) -> MutexGuard<'_, Status> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn listen(
        &self,
        session: &str,
        nudges: &Nudges,
        mut read: impl FnMut(Duration) -> Result<FrameBody, ClientError>,
    ) {
        let attached = Instant::now();
        let mut timeout = PROBE_BUDGET;
        let mut previous = None;
        self.state().last_probe = None;
        while !self.state().closed {
            match read(timeout) {
                Ok(FrameBody::AgentRuntimeState(mut runtime)) => {
                    // Readers need fresh revisions on the next pass. Only
                    // the Host's resulting attention matters immediately
                    // when the program reports a new status or progress.
                    runtime.progress = None;
                    runtime.program_status = None;
                    runtime.revision = 0;
                    runtime.observed_through_output_seq = 0;
                    if previous.as_ref() == Some(&runtime) {
                        self.state().changed = true;
                    } else {
                        previous = Some(runtime);
                        self.changed(session, nudges);
                    }
                    timeout = SILENCE;
                }
                Ok(FrameBody::ProviderConversationIdentity(_)) => {
                    let mut state = self.state();
                    if !state.closed {
                        state.changed = true;
                        nudges.nudge(session);
                    }
                }
                // Only a first-byte timeout leaves the stream readable.
                // A probe can extend an established stream, never seed it.
                Err(ClientError::Io { source, .. })
                    if previous.is_some() && source.kind() == std::io::ErrorKind::TimedOut =>
                {
                    let Some(last) = self.state().last_probe.take() else {
                        break;
                    };
                    timeout = SILENCE.saturating_sub(last.elapsed());
                    if timeout.is_zero() {
                        break;
                    }
                }
                _ => break,
            }
        }
        // A long-lived connection earns a fresh retry budget.
        if attached.elapsed() >= RESYNC {
            self.state().delay = Duration::ZERO;
        }
        self.failed(Some((nudges, session)));
    }

    fn changed(&self, session: &str, nudges: &Nudges) {
        let mut state = self.state();
        if !state.closed {
            state.healthy = true;
            state.changed = true;
            nudges.nudge(session);
        }
    }

    fn failed(&self, observer: Option<(&Nudges, &str)>) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        state.interrupt = None;
        state.healthy = false;
        // A Host can repeatedly seed and disconnect. A seed alone must
        // never reset the delay.
        state.delay = (state.delay * 2).clamp(PASS_INTERVAL, RESYNC);
        state.retry_at = Some(Instant::now() + state.delay);
        if let Some((nudges, session)) = observer {
            state.changed = true;
            nudges.nudge(session);
        }
    }
}

#[cfg(test)]
impl HostPass {
    pub(crate) async fn subscribed_host(
        &mut self,
        state: &ServiceState,
        agent: &AgentIdV1,
        nudges: &Nudges,
    ) -> impl Fn() + use<> {
        let authority = state
            .store
            .agent_checkpoint_binding_authority(agent)
            .await
            .unwrap()
            .unwrap();
        let fence = authority_fence(&authority).unwrap();
        let signal = Arc::new(Signal::default());
        let session = fence.session_id.clone();
        signal.state().identity = true;
        self.subscriptions.slots.push(Slot {
            fence,
            signal: signal.clone(),
            last: None,
            retry: false,
        });
        let nudges = nudges.clone();
        move || signal.changed(&session, &nudges)
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;
