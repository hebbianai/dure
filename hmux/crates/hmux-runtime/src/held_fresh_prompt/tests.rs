//! The writer's loop over a runtime that writes as the Windows Host does:
//! one complete write under the Host lock, decided on an unsettled read. The
//! Host, its admission and its hold are the real ones, so these run the same
//! on every system. `managed_smoke/held_fresh_prompt.rs` covers the Unix
//! runtime and `windows_native_runtime.rs` the Windows one.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use hmux_host::local_protocol::{
    AgentPromptCapabilitySelection, AgentRuntimeStateSource, FreshPromptProjection,
    FreshPromptState, ProcessProof, ScreenSnapshotProfile,
};
use hmux_host::terminal_replay::{
    AgentPromptKey, AgentRuntimeObservation, DraftGuardScope, TerminalReplayLimits,
};
use terminal_state_protocol::{
    AgentPromptInputIntent, FreshAgentPromptTarget, agent_prompt_input_intent, input_intent,
};

use super::*;
use crate::controller_input::SubmitScanner;
use crate::input_transaction::{
    FencedInputGrants, PreparedInput, PtyInput, PtyWriteOutcome, complete_synchronously,
};

const BRIEF: &[u8] = b"the brief";
const PROGRAM_BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=question:app=fixture\x07";
const PROGRAM_IDLE: &[u8] = b"\x1b]7501;state=idle:app=fixture\x07";

struct Runtime {
    signal: AgentPromptAdmissionSignal,
    host: Mutex<SessionHost>,
    fence: SessionFence,
    scanner: Mutex<SubmitScanner>,
    exiting: AtomicBool,
    /// Every write of the brief the loop tried, and what reached the PTY.
    attempts: AtomicUsize,
    written: Mutex<Vec<u8>>,
    /// The PTY takes nothing.
    pty_broken: AtomicBool,
    /// How many more writes find the PTY taking nothing, and then it works.
    pty_refuses: AtomicUsize,
    /// The PTY takes only this many bytes of the next write, then fails.
    pty_breaks_after: Mutex<Option<usize>>,
    /// What became of the brief, as each published state said it.
    published: Mutex<Vec<FreshPromptProjection>>,
    /// Output that arrives between the wait and the next write.
    overtakes: Mutex<Option<&'static [u8]>>,
    /// The same, before the write after the first.
    overtakes_second: Mutex<Option<&'static [u8]>>,
}

impl HostWriterRuntime for Runtime {
    fn admission_signal(&self) -> &AgentPromptAdmissionSignal {
        &self.signal
    }

    fn host(&self) -> &Mutex<SessionHost> {
        &self.host
    }

    fn fence(&self) -> &SessionFence {
        &self.fence
    }

    fn exiting(&self) -> bool {
        self.exiting.load(Ordering::Acquire)
    }

    fn write_for_sender(
        &self,
        intent: &InputIntent,
        input_effect: ControllerInputEffect,
        admission: &InputAdmission,
    ) -> Option<InputTransactionOutcome> {
        let overtakes = if self.attempts() == 1 {
            &self.overtakes_second
        } else {
            &self.overtakes
        };
        if let Some(output) = overtakes.lock().unwrap().take() {
            self.program_writes(output);
        }
        let outcome = self.apply(PtyInput::Structured(intent), input_effect, admission);
        self.attempts.fetch_add(1, Ordering::AcqRel);
        Some(outcome)
    }

    fn publish(&self, host: MutexGuard<'_, SessionHost>, state: AgentRuntimeStateProjection) {
        drop(host);
        self.published
            .lock()
            .unwrap()
            .push(state.fresh_prompt.expect("only the brief changed"));
    }
}

impl Runtime {
    fn new() -> Arc<Self> {
        let fence = SessionFence {
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runner_principal: "local-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
        };
        let host = SessionHost::new(
            fence.clone(),
            ProcessProof {
                process_id: 11,
                start_marker: "provider-start".into(),
            },
            24,
            80,
            TerminalReplayLimits::default(),
            2,
        )
        .unwrap();
        Arc::new(Self {
            signal: AgentPromptAdmissionSignal::default(),
            host: Mutex::new(host),
            fence,
            scanner: Mutex::new(SubmitScanner::default()),
            exiting: AtomicBool::new(false),
            attempts: AtomicUsize::new(0),
            written: Mutex::new(Vec::new()),
            pty_broken: AtomicBool::new(false),
            pty_refuses: AtomicUsize::new(0),
            pty_breaks_after: Mutex::new(None),
            published: Mutex::new(Vec::new()),
            overtakes: Mutex::new(None),
            overtakes_second: Mutex::new(None),
        })
    }

    fn apply(
        &self,
        input: PtyInput<'_>,
        input_effect: ControllerInputEffect,
        admission: &InputAdmission,
    ) -> InputTransactionOutcome {
        self.apply_at(input, input_effect, admission, Instant::now())
    }

    fn apply_at(
        &self,
        input: PtyInput<'_>,
        input_effect: ControllerInputEffect,
        admission: &InputAdmission,
        now: Instant,
    ) -> InputTransactionOutcome {
        let mut host = self.host.lock().unwrap();
        let outcome = match PreparedInput::new(
            &mut host,
            &self.fence,
            input,
            input_effect,
            admission.clone(),
        )
        .and_then(|prepared| {
            complete_synchronously(
                prepared,
                &mut host,
                &self.fence,
                &mut self.scanner.lock().unwrap(),
                now,
                |bytes| {
                    if let Some(taken) = self.pty_breaks_after.lock().unwrap().take() {
                        self.written
                            .lock()
                            .unwrap()
                            .extend_from_slice(&bytes[..taken]);
                        return PtyWriteOutcome::from_progress(
                            bytes.len(),
                            taken,
                            Err(OperationReceiptReason::PtyWriteFailed),
                        );
                    }
                    let refuses = self
                        .pty_refuses
                        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                            left.checked_sub(1)
                        })
                        .is_ok();
                    if refuses || self.pty_broken.load(Ordering::Acquire) {
                        return PtyWriteOutcome::from_progress(
                            bytes.len(),
                            0,
                            Err(OperationReceiptReason::PtyWriteFailed),
                        );
                    }
                    self.written.lock().unwrap().extend_from_slice(bytes);
                    PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
                },
            )
        }) {
            Ok(transaction) => transaction.outcome,
            Err(failure) => failure.outcome(),
        };
        drop(host);
        self.signal.notify();
        outcome
    }

    fn person_types(&self, bytes: &[u8]) {
        self.person_types_at(bytes, Instant::now());
    }

    fn person_types_at(&self, bytes: &[u8], now: Instant) {
        assert_eq!(
            self.apply_at(
                PtyInput::Bytes(bytes),
                ControllerInputEffect::DraftCapable,
                &InputAdmission::Ordinary,
                now,
            ),
            InputTransactionOutcome::Written
        );
    }

    fn program_writes(&self, output: &[u8]) {
        self.host
            .lock()
            .unwrap()
            .ingest_output(&self.fence, output)
            .unwrap();
        self.signal.notify();
    }

    /// Reports readiness and returns whether input still waits, before
    /// the writer can submit the brief itself.
    fn provider_reports_ready(&self) -> bool {
        let mut host = self.host.lock().unwrap();
        host.observe_agent_runtime_state(
            &self.fence,
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
        )
        .unwrap();
        let (state, _) = host.inspect_metadata(&self.fence).unwrap();
        let pending = state.controller_input_pending.unwrap();
        drop(host);
        self.signal.notify();
        pending
    }

    fn provider_reports_a_turn(&self) {
        self.host
            .lock()
            .unwrap()
            .observe_agent_runtime_state(
                &self.fence,
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
            )
            .unwrap();
        self.signal.notify();
    }

    fn claim(
        &self,
        admission: &InputAdmission,
        waited: AgentPromptWaitOutcome,
    ) -> Option<FreshPromptHold> {
        claim(
            &mut self.host.lock().unwrap(),
            &self.fence,
            admission,
            waited,
            self.exiting(),
        )
    }

    /// Whether the Host holds nothing any more, so another brief could be.
    fn holds_nothing(&self) -> bool {
        self.host
            .lock()
            .unwrap()
            .hold_fresh_prompt(&self.fence, AgentPromptKey::of(b"another brief"))
            .unwrap()
            == FreshPromptHold::Started
    }

    /// What the Host says became of the brief, once the state it rides on
    /// exists.
    fn fresh_prompt(&self) -> Option<FreshPromptProjection> {
        let mut host = self.host.lock().unwrap();
        host.fresh_prompt_publication();
        host.current_snapshot(ScreenSnapshotProfile::Full)
            .unwrap()
            .agent_runtime_state?
            .fresh_prompt
    }

    /// The agent runs, so the Host has a state to publish.
    fn agent_runs(&self) {
        self.host
            .lock()
            .unwrap()
            .observe_agent_runtime_state(
                &self.fence,
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProcessLifecycle),
            )
            .unwrap();
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Acquire)
    }

    /// How often the brief reached the PTY.
    fn typed(&self) -> usize {
        self.written
            .lock()
            .unwrap()
            .windows(BRIEF.len())
            .filter(|window| *window == BRIEF)
            .count()
    }
}

fn brief(text: &[u8], hold_until_admitted: bool) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: text.to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted,
            target: Some(agent_prompt_input_intent::Target::FreshAgent(
                FreshAgentPromptTarget {},
            )),
        })),
    }
}

fn admission(intent: &InputIntent) -> InputAdmission {
    InputAdmission::from_validated_structured(
        intent.intent.as_ref().unwrap(),
        Some(AgentPromptCapabilitySelection::Targeted),
        true,
        true,
        "codex",
        FencedInputGrants::default(),
    )
    .unwrap()
}

/// Holds the brief at the end of its sender's wait and starts its writer.
fn hold(runtime: &Arc<Runtime>) -> JoinHandle<()> {
    let intent = brief(BRIEF, true);
    let admission = admission(&intent);
    assert_eq!(
        runtime.claim(&admission, AgentPromptWaitOutcome::TimedOut),
        Some(FreshPromptHold::Started)
    );
    let effect =
        ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap()).unwrap();
    let mut writer = None;
    assert_eq!(
        start_writer_on(runtime, intent, effect, &admission, |write| {
            writer = Some(std::thread::spawn(write));
            Ok(())
        }),
        OperationReceiptReason::FreshPromptHeld
    );
    writer.expect("the hold started its writer")
}

/// The writer lets the brief go and returns.
fn ends(writer: JoinHandle<()>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !writer.is_finished() {
        assert!(Instant::now() < deadline, "the brief is still held");
        std::thread::sleep(Duration::from_millis(5));
    }
    writer.join().unwrap();
}

/// Claude Code behind its folder-trust question: the person's Enter answers
/// it, the provider's first report follows, and the brief is typed once.
#[test]
fn a_held_brief_is_typed_once_after_the_persons_answer_and_ends_the_hold() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.person_types(b"\r");
    assert_eq!(runtime.typed(), 0, "nothing is typed before the report");
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (1, 1));
    assert!(runtime.holds_nothing());
}

/// No process observation or dialog report preceded the provider's start.
#[test]
fn startup_choices_leave_no_pending_draft_at_the_first_report() {
    let choices: &[&[&[u8]]] = &[
        &[b"\x1b[B", b"\r"],
        &[b"\x1b[A", b"\r"],
        &[b"\t", b"\r"],
        &[b"\x1b", b"\r"],
        &[b"1", b"\r"],
        &[b"hi", b"\x7f", b"\x7f", b"\r"],
        &[b"\x1b[B\r"],
        &[b"\t\r"],
        &[b"1\r"],
        &[b"hi\x7f\x7f\r"],
    ];
    for &keys in choices {
        let runtime = Runtime::new();
        let writer = hold(&runtime);
        for key in keys {
            runtime.person_types(key);
        }
        assert_eq!(runtime.typed(), 0, "{keys:?}");
        assert!(!runtime.provider_reports_ready(), "{keys:?}");
        ends(writer);
        assert_eq!((runtime.attempts(), runtime.typed()), (1, 1), "{keys:?}");
        assert!(runtime.holds_nothing());
    }
}

#[test]
fn a_persons_line_before_the_first_report_keeps_the_brief_out() {
    for (line, submitted) in [("mine", false), ("1", false), ("mine", true), ("x", true)] {
        let runtime = Runtime::new();
        let writer = hold(&runtime);
        runtime.person_types(line.as_bytes());
        if submitted {
            runtime.person_types(b"\r");
        }
        assert_eq!(runtime.provider_reports_ready(), !submitted);
        ends(writer);
        assert_eq!(runtime.typed(), 0);
    }
}

/// Claude Code's folder-trust question takes a number: once the program that
/// reports it was quiet, `1` answers it as Enter does, and the brief is typed
/// once after the first report (#4363). Right after output it may be a prompt
/// of the person's own, and the brief goes.
#[test]
fn a_held_brief_outlasts_a_number_that_answers_a_quiet_programs_question() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.program_writes(PROGRAM_BLOCKED);
    runtime.person_types_at(b"1", Instant::now() + Duration::from_millis(300));
    runtime.program_writes(PROGRAM_IDLE);
    assert_eq!(runtime.typed(), 0, "nothing is typed before the report");
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (1, 1));
    assert!(runtime.holds_nothing());

    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.program_writes(PROGRAM_BLOCKED);
    runtime.person_types(b"1");
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (0, 0));
}

/// The person's own prompt spends the brief's attempt: at once when they
/// typed it, and by the turn the first report shows when they did not.
#[test]
fn a_held_brief_goes_untyped_once_its_attempt_is_over() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.person_types(b"my own\r");
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (0, 0));
    assert!(runtime.holds_nothing());

    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.person_types(b"\x1b[A");
    runtime.person_types(b"\r");
    runtime.provider_reports_a_turn();
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!(runtime.typed(), 0);
    assert!(runtime.holds_nothing());
}

/// A Host that exits lets the brief go, also when the agent became ready at
/// the same moment.
#[test]
fn a_held_brief_goes_untyped_when_the_host_exits() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.exiting.store(true, Ordering::Release);
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (0, 0));
    assert!(runtime.holds_nothing());
}

/// The Host tries a write the terminal took nothing of once more itself, and
/// only then lets the brief go.
#[test]
fn a_write_that_failed_twice_ends_the_hold() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.pty_broken.store(true, Ordering::Release);
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (2, 0));
    assert_eq!(
        runtime.fresh_prompt(),
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::WriteFailed
        ))
    );
    assert!(runtime.holds_nothing());
}

/// The second write is a brief written like any other, once.
#[test]
fn a_write_that_failed_once_is_tried_again_by_the_host() {
    let runtime = Runtime::new();
    runtime.agent_runs();
    let writer = hold(&runtime);
    runtime.pty_refuses.store(1, Ordering::Release);
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (2, 1));
    // The state the write itself publishes says it is written.
    assert_eq!(
        *runtime.published.lock().unwrap(),
        [FreshPromptProjection::HELD]
    );
    assert_eq!(runtime.fresh_prompt(), Some(FreshPromptProjection::WRITTEN));
}

/// The second write keeps the brief's admission: a dialog that opened since
/// is not typed into, and the person's own prompt goes first.
#[test]
fn the_second_write_waits_for_the_same_admission() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.pty_refuses.store(1, Ordering::Release);
    *runtime.overtakes_second.lock().unwrap() = Some(PROGRAM_BLOCKED);
    runtime.provider_reports_ready();
    let deadline = Instant::now() + Duration::from_secs(30);
    while runtime.attempts() < 2 {
        assert!(Instant::now() < deadline, "the write was not tried again");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(runtime.typed(), 0, "nothing is typed into the dialog");
    assert!(!writer.is_finished(), "the brief is still held");
    runtime.program_writes(PROGRAM_IDLE);
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (3, 1));

    let runtime = Runtime::new();
    let writer = hold(&runtime);
    runtime.pty_refuses.store(1, Ordering::Release);
    *runtime.overtakes_second.lock().unwrap() = Some(PROGRAM_BLOCKED);
    runtime.provider_reports_ready();
    while runtime.attempts() < 2 {
        assert!(Instant::now() < deadline, "the write was not tried again");
        std::thread::sleep(Duration::from_millis(5));
    }
    runtime.person_types(b"my own\r");
    runtime.program_writes(PROGRAM_IDLE);
    ends(writer);
    assert_eq!(runtime.typed(), 0);
    assert_eq!(
        runtime.fresh_prompt(),
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::PersonPrompt
        ))
    );
}

/// Some bytes of the brief are in the program, so it is neither tried again
/// nor said to be not given: it reads as written.
#[test]
fn a_write_that_broke_off_is_written_and_not_tried_again() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    *runtime.pty_breaks_after.lock().unwrap() = Some(4);
    runtime.provider_reports_ready();
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (1, 0));
    assert_eq!(runtime.fresh_prompt(), Some(FreshPromptProjection::WRITTEN));
}

/// Each end of a hold is published with its reason.
#[test]
fn the_end_of_a_hold_says_why_the_brief_was_let_go() {
    let runtime = Runtime::new();
    runtime.agent_runs();
    let writer = hold(&runtime);
    runtime.person_types(b"my own\r");
    ends(writer);
    assert_eq!(
        *runtime.published.lock().unwrap(),
        [
            FreshPromptProjection::HELD,
            FreshPromptProjection::let_go(FreshPromptLetGoReason::PersonPrompt)
        ]
    );

    let runtime = Runtime::new();
    runtime.agent_runs();
    let writer = hold(&runtime);
    runtime.exiting.store(true, Ordering::Release);
    runtime.signal.notify();
    ends(writer);
    assert_eq!(
        *runtime.published.lock().unwrap(),
        [
            FreshPromptProjection::HELD,
            FreshPromptProjection::let_go(FreshPromptLetGoReason::AgentExited)
        ]
    );

    let runtime = Runtime::new();
    runtime.agent_runs();
    let writer = hold(&runtime);
    runtime
        .host
        .lock()
        .unwrap()
        .observe_agent_runtime_state(&runtime.fence, AgentRuntimeObservation::exited())
        .unwrap();
    runtime.signal.notify();
    ends(writer);
    assert_eq!(
        runtime.fresh_prompt(),
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::AgentExited
        ))
    );
}

/// The provider's exit keeps the answer in the epoch's last state, and the
/// epoch after it starts without one.
#[test]
fn an_exited_epoch_keeps_what_became_of_its_brief_and_the_next_has_none() {
    let runtime = Runtime::new();
    runtime.agent_runs();
    let writer = hold(&runtime);
    let successor = SessionFence {
        runner_instance: "runner-2".into(),
        channel_epoch: 2,
        terminal_epoch: "terminal-2".into(),
        ..runtime.fence.clone()
    };
    {
        let mut host = runtime.host.lock().unwrap();
        let completed = host
            .complete_provider(
                &runtime.fence,
                hmux_host::provider_epoch::ProviderExitStatus {
                    exit_code: Some(0),
                    platform_status: None,
                    reason: "exited".into(),
                    kind: hmux_host::provider_epoch::ProviderExitKind::Normal,
                    created_unix_ms: 1,
                    failure: None,
                },
            )
            .unwrap();
        assert_eq!(
            completed
                .final_snapshot
                .agent_runtime_state
                .unwrap()
                .fresh_prompt
                .unwrap(),
            FreshPromptProjection::let_go(FreshPromptLetGoReason::AgentExited)
        );
        host.begin_replacement(
            &runtime.fence,
            successor.clone(),
            ProcessProof {
                process_id: 12,
                start_marker: "successor-start".into(),
            },
        )
        .unwrap();
        let started = host
            .observe_agent_runtime_state(
                &successor,
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProcessLifecycle),
            )
            .unwrap()
            .expect("the successor's first state");
        assert_eq!(started.terminal_epoch, "terminal-2");
        assert_eq!(started.fresh_prompt, None);
    }
    // The predecessor's writer ends without touching the successor.
    runtime.signal.notify();
    ends(writer);
    assert_eq!(
        runtime
            .fresh_prompt()
            .map(|fresh_prompt| fresh_prompt.state),
        None::<FreshPromptState>
    );
}

/// The sender is told that the brief was not written, and the Host holds
/// nothing, so the sender may try again.
#[test]
fn a_writer_that_cannot_start_ends_the_hold_and_tells_the_sender() {
    let runtime = Runtime::new();
    let intent = brief(BRIEF, true);
    let admission = admission(&intent);
    assert_eq!(
        runtime.claim(&admission, AgentPromptWaitOutcome::TimedOut),
        Some(FreshPromptHold::Started)
    );
    let effect =
        ControllerInputEffect::from_non_resize_structured(intent.intent.as_ref().unwrap()).unwrap();
    assert_eq!(
        start_writer_on(&runtime, intent, effect, &admission, |_| {
            Err(std::io::ErrorKind::WouldBlock.into())
        }),
        OperationReceiptReason::AgentRuntimeChanged
    );
    assert_eq!(runtime.attempts(), 0);
    assert!(runtime.holds_nothing());
}

/// A dialog that opens between the wait and the write refuses that write
/// before its first byte: the brief waits again and is typed once the dialog
/// closes.
#[test]
fn an_overtaken_write_waits_again() {
    let runtime = Runtime::new();
    let writer = hold(&runtime);
    *runtime.overtakes.lock().unwrap() = Some(PROGRAM_BLOCKED);
    runtime.provider_reports_ready();
    let deadline = Instant::now() + Duration::from_secs(30);
    while runtime.attempts() == 0 {
        assert!(Instant::now() < deadline, "the write was not tried");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(runtime.typed(), 0, "nothing is typed into the dialog");
    assert!(!writer.is_finished(), "the brief is still held");
    runtime.program_writes(PROGRAM_IDLE);
    ends(writer);
    assert_eq!((runtime.attempts(), runtime.typed()), (2, 1));
    assert!(runtime.holds_nothing());
}

/// While the Host holds the brief a sender's guarded write waits. The end of
/// the hold frees it and wakes it.
#[test]
fn the_end_of_a_hold_wakes_the_writes_that_wait_for_it() {
    let runtime = Runtime::new();
    let intent = brief(BRIEF, true);
    assert_eq!(
        runtime.claim(&admission(&intent), AgentPromptWaitOutcome::TimedOut),
        Some(FreshPromptHold::Started)
    );
    let guarded = InputAdmission::DraftGuarded {
        wait: Duration::from_secs(1),
        scope: DraftGuardScope::Whole,
    };
    let readiness = || {
        guarded
            .host_readiness(&runtime.host.lock().unwrap(), &runtime.fence)
            .unwrap()
    };
    assert_eq!(readiness(), AgentPromptAdmission::Pending);
    let before = runtime.signal.revision();
    release(runtime.as_ref(), &admission(&intent), HoldEnd::Over);
    assert_eq!(readiness(), AgentPromptAdmission::Eligible);
    assert_ne!(runtime.signal.revision(), before, "the waiting write wakes");
}

/// Only a fresh brief whose sender asked for it is held, and only when its
/// wait ran out with the start still converging. One is held at a time.
#[test]
fn a_hold_is_claimed_only_for_a_start_that_still_converges() {
    use AgentPromptWaitOutcome::{Refused, TimedOut};

    let runtime = Runtime::new();
    let asked = admission(&brief(BRIEF, true));
    assert_eq!(
        runtime.claim(&admission(&brief(BRIEF, false)), TimedOut),
        None
    );
    assert_eq!(runtime.claim(&asked, Refused), None);
    runtime.exiting.store(true, Ordering::Release);
    assert_eq!(runtime.claim(&asked, TimedOut), None);
    runtime.exiting.store(false, Ordering::Release);

    assert_eq!(
        runtime.claim(&asked, TimedOut),
        Some(FreshPromptHold::Started)
    );
    assert_eq!(
        runtime.claim(&asked, TimedOut),
        Some(FreshPromptHold::AlreadyHeld)
    );
    assert_eq!(
        runtime.claim(&admission(&brief(b"another brief", true)), TimedOut),
        None
    );

    let spent = Runtime::new();
    spent.person_types(b"my own\r");
    assert_eq!(spent.claim(&asked, TimedOut), None);
}

#[test]
fn a_silent_gemini_resume_without_a_process_refuses_the_hold_at_timeout() {
    use hmux_host::local_protocol::ProviderConversationIdentitySource;
    use hmux_host::terminal_replay::ProviderConversationIdentityObservation;
    let runtime = Runtime::new();
    runtime
        .host
        .lock()
        .unwrap()
        .observe_provider_conversation_identity(
            &runtime.fence,
            ProviderConversationIdentityObservation::new(
                "gemini",
                "resumed",
                ProviderConversationIdentitySource::LaunchRequest,
            ),
        )
        .unwrap();
    assert_eq!(
        runtime.claim(
            &admission(&brief(BRIEF, true)),
            AgentPromptWaitOutcome::TimedOut
        ),
        None
    );
    assert_eq!(runtime.typed(), 0);
}
