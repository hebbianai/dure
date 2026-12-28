use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use hmux_host::local_protocol::{OperationReceiptReason, SessionFence};
use hmux_host::session_host::SessionHost;
use hmux_host::terminal_replay::{AgentPromptAdmission, AgentPromptTarget};

use crate::Result;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgentPromptWaitOutcome {
    Ready,
    Refused,
    TimedOut,
}

impl AgentPromptWaitOutcome {
    pub(crate) fn not_written_reason(self, host_exiting: bool) -> Option<OperationReceiptReason> {
        match self {
            Self::Ready => None,
            Self::Refused | Self::TimedOut => Some(if host_exiting {
                OperationReceiptReason::HostExiting
            } else {
                OperationReceiptReason::AgentRuntimeChanged
            }),
        }
    }
}

/// How long a waiter goes at most before it looks at the Host again with
/// no wake. Some of the Host's readiness lapses with time alone, such as how
/// long a brief on its way goes before a sender's write (`held_brief`,
/// `brief_submit`), and no event wakes a waiter then.
const RECHECK_AFTER: Duration = Duration::from_millis(500);

/// Wake coordination for Host-owned agent-prompt readiness. The revision is
/// deliberately not readiness state; every observation is re-derived from the
/// authoritative SessionHost while holding its own lock.
#[derive(Default)]
struct AgentPromptAdmissionState {
    revision: u64,
    in_flight_publications: usize,
    sealed: bool,
    /// The places of the prompts that wait in line (`PlaceInLine`), oldest
    /// first, and the next place to give. Only the Unix runtime gives places:
    /// the Windows runtime admits a prompt that waits without one.
    line: VecDeque<u64>,
    #[cfg(unix)]
    next_place: u64,
}

#[derive(Default)]
pub(crate) struct AgentPromptAdmissionSignal {
    state: Mutex<AgentPromptAdmissionState>,
    changed: Condvar,
}

pub(crate) struct AgentPromptPublicationPermit<'a> {
    signal: &'a AgentPromptAdmissionSignal,
}

/// A prompt's place among the prompts that wait for the person's own Enter
/// (`InputAdmission::waits_in_line`). The Host admits each only once those
/// that came before it were written or gave up, so they go in in the order
/// they came, each as its own prompt. Leaving the line, by drop, wakes the
/// others.
pub(crate) struct PlaceInLine<'a> {
    signal: &'a AgentPromptAdmissionSignal,
    place: u64,
}

impl Drop for PlaceInLine<'_> {
    fn drop(&mut self) {
        let mut state = self
            .signal
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.line.retain(|place| *place != self.place);
        state.revision = state.revision.wrapping_add(1);
        self.signal.changed.notify_all();
    }
}

/// A sender's write of a fresh brief, which the Host counts while it lasts
/// (`SessionHost::fresh_prompt_write_began`): a sender's guarded write waits
/// for the brief to go first. Its end wakes the writes that wait.
pub(crate) struct FreshPromptWrite<'a> {
    signal: &'a AgentPromptAdmissionSignal,
    host: &'a Mutex<SessionHost>,
    fence: &'a SessionFence,
}

impl Drop for FreshPromptWrite<'_> {
    fn drop(&mut self) {
        if let Ok(mut host) = self.host.lock() {
            host.fresh_prompt_write_ended(self.fence);
        }
        self.signal.notify();
    }
}

impl Drop for AgentPromptPublicationPermit<'_> {
    fn drop(&mut self) {
        let Ok(mut state) = self.signal.state.lock() else {
            return;
        };
        state.in_flight_publications = state.in_flight_publications.saturating_sub(1);
        self.signal.changed.notify_all();
    }
}

impl AgentPromptAdmissionSignal {
    pub(crate) fn notify(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.revision = state.revision.wrapping_add(1);
        self.changed.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn revision(&self) -> u64 {
        self.state.lock().unwrap().revision
    }

    /// Counts a write to `target` in the Host while the returned guard
    /// lives, when it is a fresh brief; see `FreshPromptWrite`. A Host that
    /// cannot count it refuses the write itself, under its own checks.
    pub(crate) fn fresh_prompt_write<'a>(
        &'a self,
        host: &'a Mutex<SessionHost>,
        fence: &'a SessionFence,
        target: &AgentPromptTarget,
    ) -> Option<FreshPromptWrite<'a>> {
        if !target.is_fresh() {
            return None;
        }
        host.lock().ok()?.fresh_prompt_write_began(fence).ok()?;
        Some(FreshPromptWrite {
            signal: self,
            host,
            fence,
        })
    }

    /// Takes the last place in the line of prompts that wait; see
    /// `PlaceInLine`.
    #[cfg(unix)]
    pub(crate) fn take_place(&self) -> Result<PlaceInLine<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "agent prompt admission signal lock poisoned")?;
        let place = state.next_place;
        state.next_place = place.wrapping_add(1);
        state.line.push_back(place);
        Ok(PlaceInLine {
            signal: self,
            place,
        })
    }

    pub(crate) fn begin_publication(&self) -> Result<AgentPromptPublicationPermit<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "agent prompt admission signal lock poisoned")?;
        if state.sealed {
            return Err("agent prompt publication is already sealed".into());
        }
        state.in_flight_publications = state
            .in_flight_publications
            .checked_add(1)
            .ok_or("agent prompt publication count exhausted")?;
        Ok(AgentPromptPublicationPermit { signal: self })
    }

    /// Makes provider exit visible, wakes waiters, and prevents Exit from
    /// overtaking any correlated prompt receipt already being produced.
    pub(crate) fn seal_and_wait_for_publications(&self) -> Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| "agent prompt admission signal lock poisoned")?;
        state.sealed = true;
        state.revision = state.revision.wrapping_add(1);
        self.changed.notify_all();
        while state.in_flight_publications != 0 {
            state = self
                .changed
                .wait(state)
                .map_err(|_| "agent prompt publication wait poisoned")?;
        }
        Ok(())
    }

    /// Waits up to `timeout` until `observe` finds the write admitted, and,
    /// for one with a `place` in line, until those before it are gone too.
    pub(crate) fn wait(
        &self,
        timeout: Duration,
        place: Option<&PlaceInLine<'_>>,
        mut observe: impl FnMut() -> Result<AgentPromptAdmission>,
    ) -> Result<AgentPromptWaitOutcome> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or("agent prompt admission deadline overflowed")?;
        loop {
            let observed_revision = self
                .state
                .lock()
                .map_err(|_| "agent prompt admission signal lock poisoned")?
                .revision;
            let observation_started = Instant::now();
            match observe()? {
                AgentPromptAdmission::Eligible if self.first_in_line(place)? => {
                    return Ok(AgentPromptWaitOutcome::Ready);
                }
                // Admitted, but behind a prompt that came first.
                AgentPromptAdmission::Eligible => {}
                AgentPromptAdmission::Refused => {
                    return Ok(AgentPromptWaitOutcome::Refused);
                }
                AgentPromptAdmission::Pending => {}
            }

            // Only an observation that began at or after the deadline may end
            // the wait; one the deadline overtook earns another Host check.
            if observation_started >= deadline {
                return Ok(AgentPromptWaitOutcome::TimedOut);
            }
            let now = Instant::now();
            let revision = self
                .state
                .lock()
                .map_err(|_| "agent prompt admission signal lock poisoned")?;
            if revision.revision != observed_revision {
                continue;
            }
            let (next, timed_out) = self
                .changed
                .wait_timeout_while(
                    revision,
                    deadline.saturating_duration_since(now).min(RECHECK_AFTER),
                    |current| current.revision == observed_revision,
                )
                .map_err(|_| "agent prompt admission signal wait poisoned")?;
            if timed_out.timed_out() && next.revision == observed_revision {
                // Look again: readiness that lapsed with time, or a transition
                // racing the deadline, is decided by the authoritative Host
                // observation, not this wake token.
                continue;
            }
        }
    }

    /// Whether no prompt that came before the one at `place` still waits.
    fn first_in_line(&self, place: Option<&PlaceInLine<'_>>) -> Result<bool> {
        let Some(place) = place else {
            return Ok(true);
        };
        Ok(self
            .state
            .lock()
            .map_err(|_| "agent prompt admission signal lock poisoned")?
            .line
            .front()
            .is_none_or(|first| *first == place.place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    #[test]
    fn notification_only_rechecks_authoritative_readiness() {
        let signal = Arc::new(AgentPromptAdmissionSignal::default());
        let eligible = Arc::new(AtomicBool::new(false));
        let worker_signal = Arc::clone(&signal);
        let worker_eligible = Arc::clone(&eligible);
        let worker = thread::spawn(move || {
            worker_signal
                .wait(Duration::from_secs(1), None, || {
                    Ok(if worker_eligible.load(Ordering::Acquire) {
                        AgentPromptAdmission::Eligible
                    } else {
                        AgentPromptAdmission::Pending
                    })
                })
                .unwrap()
        });

        eligible.store(true, Ordering::Release);
        signal.notify();
        assert_eq!(worker.join().unwrap(), AgentPromptWaitOutcome::Ready);
    }

    #[test]
    fn missing_provider_event_times_out_without_inventing_readiness() {
        let signal = AgentPromptAdmissionSignal::default();
        assert_eq!(
            signal
                .wait(Duration::from_millis(1), None, || {
                    Ok(AgentPromptAdmission::Pending)
                })
                .unwrap(),
            AgentPromptWaitOutcome::TimedOut
        );
    }

    #[test]
    fn deadline_rechecks_authoritative_readiness_before_timing_out() {
        use std::sync::atomic::AtomicUsize;

        let signal = AgentPromptAdmissionSignal::default();
        let observations = AtomicUsize::new(0);
        let timeout = Duration::from_millis(100);
        assert_eq!(
            signal
                .wait(timeout, None, || {
                    Ok(if observations.fetch_add(1, Ordering::AcqRel) == 0 {
                        // The deadline passes while this observation runs.
                        thread::sleep(timeout);
                        AgentPromptAdmission::Pending
                    } else {
                        AgentPromptAdmission::Eligible
                    })
                })
                .unwrap(),
            AgentPromptWaitOutcome::Ready
        );
        assert_eq!(observations.load(Ordering::Acquire), 2);
    }

    /// Readiness that comes with time alone, and no wake, is seen well
    /// before the deadline: the wait looks again every `RECHECK_AFTER`. A
    /// wait that looked again only when woken would return at its deadline,
    /// a minute later, however fast the runner.
    #[test]
    fn readiness_that_lapses_with_no_wake_is_seen_before_the_deadline() {
        const TIMEOUT: Duration = Duration::from_secs(60);
        let signal = AgentPromptAdmissionSignal::default();
        let started = Instant::now();
        let ready_at = started + RECHECK_AFTER;
        assert_eq!(
            signal
                .wait(TIMEOUT, None, || {
                    Ok(if Instant::now() >= ready_at {
                        AgentPromptAdmission::Eligible
                    } else {
                        AgentPromptAdmission::Pending
                    })
                })
                .unwrap(),
            AgentPromptWaitOutcome::Ready
        );
        assert!(started.elapsed() < TIMEOUT / 2);
    }

    /// Two prompts that wait for the person's Enter go in in the order they
    /// came, each as its own: the later one, admitted too, waits until the
    /// earlier one left the line, written or not.
    #[test]
    #[cfg(unix)]
    fn prompts_in_line_are_admitted_in_the_order_they_came() {
        use std::sync::mpsc;

        let signal = Arc::new(AgentPromptAdmissionSignal::default());
        let first = signal.take_place().unwrap();
        let later_signal = Arc::clone(&signal);
        let (admitted_tx, admitted_rx) = mpsc::channel();
        let later = thread::spawn(move || {
            let place = later_signal.take_place().unwrap();
            let outcome = later_signal
                .wait(Duration::from_secs(10), Some(&place), || {
                    Ok(AgentPromptAdmission::Eligible)
                })
                .unwrap();
            admitted_tx.send(outcome).unwrap();
        });

        assert!(
            admitted_rx
                .recv_timeout(RECHECK_AFTER + RECHECK_AFTER / 2)
                .is_err(),
            "the later prompt went before the first"
        );
        assert_eq!(
            signal
                .wait(Duration::from_secs(1), Some(&first), || {
                    Ok(AgentPromptAdmission::Eligible)
                })
                .unwrap(),
            AgentPromptWaitOutcome::Ready
        );
        drop(first);
        assert_eq!(
            admitted_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            AgentPromptWaitOutcome::Ready
        );
        later.join().unwrap();
        assert!(signal.state.lock().unwrap().line.is_empty());
    }

    /// A prompt kept behind another in line until its own wait ends gives up
    /// as any wait that ran out does.
    #[test]
    #[cfg(unix)]
    fn a_prompt_behind_another_until_its_wait_ends_is_not_admitted() {
        let signal = AgentPromptAdmissionSignal::default();
        let _first = signal.take_place().unwrap();
        let later = signal.take_place().unwrap();
        assert_eq!(
            signal
                .wait(Duration::from_millis(50), Some(&later), || {
                    Ok(AgentPromptAdmission::Eligible)
                })
                .unwrap(),
            AgentPromptWaitOutcome::TimedOut
        );
    }

    #[test]
    fn final_wait_outcome_maps_to_one_shared_not_written_reason() {
        assert_eq!(
            AgentPromptWaitOutcome::Ready.not_written_reason(false),
            None
        );
        assert_eq!(
            AgentPromptWaitOutcome::Refused.not_written_reason(false),
            Some(OperationReceiptReason::AgentRuntimeChanged)
        );
        assert_eq!(
            AgentPromptWaitOutcome::TimedOut.not_written_reason(false),
            Some(OperationReceiptReason::AgentRuntimeChanged)
        );
        assert_eq!(
            AgentPromptWaitOutcome::TimedOut.not_written_reason(true),
            Some(OperationReceiptReason::HostExiting)
        );
    }

    #[test]
    fn exit_seal_waits_for_the_correlated_prompt_publication() {
        use std::sync::mpsc;

        let signal = Arc::new(AgentPromptAdmissionSignal::default());
        let permit = signal.begin_publication().unwrap();
        let worker_signal = Arc::clone(&signal);
        let (sealed_tx, sealed_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            worker_signal.seal_and_wait_for_publications().unwrap();
            sealed_tx.send(()).unwrap();
        });

        let mut state = signal.state.lock().unwrap();
        while !state.sealed {
            state = signal.changed.wait(state).unwrap();
        }
        drop(state);
        assert!(sealed_rx.try_recv().is_err());
        drop(permit);
        sealed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
        assert!(signal.begin_publication().is_err());
    }
}
