use std::sync::MutexGuard;

use hmux_host::terminal_replay::IngestedTerminalOutput;
#[cfg(feature = "terminal-state-stream")]
use hmux_host::terminal_replay::ProgramStatusRead;
use hmux_local_platform::transport::fd::SelfPipe;

use super::*;

/// How many reads an input's settle applies to a program that keeps writing.
/// One read takes everything readable, so a settle normally ends at its
/// second read.
#[cfg(feature = "terminal-state-stream")]
const MAX_SETTLE_READS: usize = 16;

pub(super) fn output_loop(state: Arc<ServerState>) {
    let wake = state.pty_input_serial.output_wake();
    loop {
        // Avoid spinning on POLLOUT while a compound user frame owns the
        // writer. A new input frame also drains earlier replies itself, and
        // the end of every frame wakes this loop to look again.
        let replies_ready = state.pty_input_serial.try_lock_for_output().is_some()
            && lock_pty_writer_preserving_liveness(&state.pty_io, "reply readiness").has_replies();
        match poll_pty_or_wake(
            state.pty_fd,
            libc::POLLIN
                | libc::POLLHUP
                | libc::POLLERR
                | if replies_ready { libc::POLLOUT } else { 0 },
            wake,
        ) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        if hold_pty_output_for_test() {
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        // Sampling bytes and applying them to the Host is one terminal I/O
        // transaction. Resize takes the same lock across its kernel and Host
        // mutations, so bytes read at one geometry cannot be interpreted at
        // another geometry.
        let input = state.pty_input_serial.try_lock_for_output();
        let mut pty_io = lock_pty_writer_preserving_liveness(&state.pty_io, "output");
        if input.is_some() {
            flush_replies(&mut pty_io);
        }
        let read = read_pty_output(&state, &mut pty_io, input.is_some());
        drop(pty_io);
        drop(input);
        let mut reports = OutputReports::new(&state);
        match read {
            OutputRead::Applied(publication) => {
                // A program that writes is inspected at the first step again.
                state.inspection_pace.saw_output();
                publication.publish(&state, &mut reports);
            }
            OutputRead::MutationStopped(stop) => reports.push(OutputReport::MutationStopped(stop)),
            OutputRead::Discarded | OutputRead::Idle => {}
            OutputRead::Closed => break,
        }
    }
}

/// Applies the output readable at decision time before an input whose
/// admission reads it. A program draws a dialog and reports it (OSC 7501
/// `blocked`) in one go, so a decision taken while those bytes still sit in
/// the PTY would type into the dialog. Returns holding the PTY I/O lock once a read
/// finds nothing more, so the decision taken under it reads what the PTY had
/// for it (`Settled`). A program that keeps writing is read
/// `MAX_SETTLE_READS` times; the decision then misses what it wrote during
/// the last read (`Unsettled`).
///
/// The caller holds the input frame, so what the reads leave to report goes
/// to `reports`, which report once the caller lets the frame go; see
/// `OutputReport`.
#[cfg(feature = "terminal-state-stream")]
pub(super) fn settle_pty_output<'a>(
    state: &'a ServerState,
    mut pty_io: MutexGuard<'a, pty_io::PtyIo>,
    reports: &mut OutputReports<'_>,
) -> (MutexGuard<'a, pty_io::PtyIo>, ProgramStatusRead) {
    for _ in 0..MAX_SETTLE_READS {
        match read_pty_output(state, &mut pty_io, true) {
            OutputRead::Idle | OutputRead::Closed => return (pty_io, ProgramStatusRead::Settled),
            OutputRead::Discarded => {}
            OutputRead::Applied(publication) => {
                drop(pty_io);
                publication.publish(state, reports);
                pty_io = lock_pty_writer_preserving_liveness(&state.pty_io, "input settle");
            }
            OutputRead::MutationStopped(stop) => {
                reports.push(OutputReport::MutationStopped(stop));
            }
        }
    }
    (pty_io, ProgramStatusRead::Unsettled)
}

/// What one PTY read did. Publishing waits until the caller released the PTY
/// I/O lock, and reporting until it holds no input frame either; see
/// `OutputReport`.
enum OutputRead<'a> {
    /// The Host applied the bytes; publish them.
    Applied(Box<OutputPublication<'a>>),
    /// The terminal model failed on the bytes and stopped for this provider
    /// epoch; report it.
    MutationStopped(MutationStop),
    /// Read and drained without the terminal model, which stopped earlier.
    Discarded,
    /// Nothing is readable now.
    Idle,
    /// The PTY ended or failed, or the Host is gone: output stops.
    Closed,
}

/// Reads once from the PTY under the caller's PTY I/O lock and applies the
/// bytes to the Host, so a Host decision taken later under that lock reads
/// them. `input_held` says the caller holds the input frame serialization,
/// so terminal replies may go out at once.
fn read_pty_output<'a>(
    state: &'a ServerState,
    pty_io: &mut pty_io::PtyIo,
    input_held: bool,
) -> OutputRead<'a> {
    let bytes = match pty_io.read_output() {
        Ok([]) => return OutputRead::Closed,
        Ok(bytes) => bytes,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            return OutputRead::Idle;
        }
        Err(_) => return OutputRead::Closed,
    };
    #[cfg(feature = "terminal-state-stream")]
    let observed_at = Instant::now();
    if state.terminal_mutation_stopped.load(Ordering::Acquire) {
        return OutputRead::Discarded;
    }
    if pause_after_pty_read_before_ingest_for_test().is_err() {
        return OutputRead::Closed;
    }
    // Collect terminal replies in the bounded I/O queue. They share
    // controller-input ordering, but never stop this reader on a full PTY or
    // perform I/O under the terminal-state lock.
    let Ok(mut host) = state.host.lock() else {
        return OutputRead::Closed;
    };
    let injected_failure = fail_terminal_mutation_for_test().unwrap_or(false);
    let ingested = match if injected_failure {
        Err(SessionHostError::TerminalReplay(
            TerminalReplayError::TerminalStateRevisionExhausted,
        ))
    } else {
        host.ingest_output(&state.fence, bytes)
    } {
        Ok(ingested) => ingested,
        Err(error) => {
            eprintln!("hmux-runtime: terminal output mutation failed: {error}");
            // The terminal model cannot safely resume in this provider epoch,
            // but presentation failure must never apply backpressure to the
            // provider. Later reads keep consuming the PTY without creating a
            // second model authority.
            host.stop_reading_output();
            state
                .terminal_mutation_stopped
                .store(true, Ordering::Release);
            return OutputRead::MutationStopped(MutationStop {
                output_sequence: host.current_output_seq(),
                #[cfg(feature = "terminal-state-stream")]
                cause: error.to_string(),
            });
        }
    };
    // Order this read's frames before the Host admits any later state, as
    // every other publisher does: a republished agent state must not reach
    // clients behind a newer revision.
    let Ok(publish_order) = state.publish_order.lock() else {
        return OutputRead::Closed;
    };
    drop(host);
    if ingested.pty_reply_overflow || !pty_io.enqueue_replies(&ingested.pty_replies) {
        eprintln!(
            "hmux-runtime: terminal-generated PTY reply budget exhausted; dropping the reply batch"
        );
    } else if input_held {
        flush_replies(pty_io);
    }
    OutputRead::Applied(Box::new(OutputPublication {
        ingested,
        #[cfg(feature = "terminal-state-stream")]
        observed_at,
        publish_order,
    }))
}

/// One applied read, holding the publish order taken before the Host was
/// released.
struct OutputPublication<'a> {
    ingested: IngestedTerminalOutput,
    #[cfg(feature = "terminal-state-stream")]
    observed_at: Instant,
    publish_order: MutexGuard<'a, ()>,
}

impl OutputPublication<'_> {
    /// Publishes the read in order (its delta, the agent state it changed,
    /// its terminal records and the viewport's dirty mark), then wakes a
    /// write waiting on the program's status. Only leaf locks are taken, so
    /// an input frame may be held. What the read degraded goes to `reports`.
    fn publish(self: Box<Self>, state: &ServerState, reports: &mut OutputReports<'_>) {
        let Self {
            ingested,
            #[cfg(feature = "terminal-state-stream")]
            observed_at,
            publish_order,
        } = *self;
        #[cfg(feature = "terminal-state-stream")]
        let output_sequence = ingested.delta.output_seq;
        #[cfg(feature = "terminal-state-stream")]
        if ingested.terminal_event_overflow {
            eprintln!("hmux-runtime: terminal event budget exhausted; dropped the oversized event");
        }
        state.broadcast_ordered(FrameBody::OutputDelta(ingested.delta));
        // A republished agent state observes this delta, so it follows it.
        if let Some(runtime_state) = ingested.agent_runtime_state {
            state.broadcast_ordered(FrameBody::AgentRuntimeState(runtime_state));
        }
        #[cfg(feature = "terminal-state-stream")]
        let mut terminal_publication_failed = false;
        #[cfg(feature = "terminal-state-stream")]
        for record in ingested.terminal_records {
            terminal_publication_failed |= !state.broadcast_terminal_record_ordered(record);
        }
        #[cfg(feature = "terminal-state-stream")]
        let viewport_publication_failed = ingested.presentation_degradation.is_none()
            && !state
                .viewport_publication
                .mark_output_dirty(output_sequence, observed_at);
        drop(publish_order);
        #[cfg(feature = "terminal-state-stream")]
        {
            // A write waiting for the person's terminal looks again.
            if ingested.program_records_changed {
                state.agent_prompt_admission.notify();
            }
            let viewport = if terminal_publication_failed {
                Some(ViewportFailure::EventPublication)
            } else if let Some(degradation) = ingested.presentation_degradation {
                Some(ViewportFailure::Presentation(degradation))
            } else if viewport_publication_failed {
                Some(ViewportFailure::Publication)
            } else {
                None
            };
            if ingested.history_degradation.is_some() || viewport.is_some() {
                reports.push(OutputReport::Degraded(OutputDegradation {
                    output_sequence,
                    history: ingested.history_degradation,
                    viewport,
                }));
            }
        }
        #[cfg(not(feature = "terminal-state-stream"))]
        let _ = reports;
    }
}

/// What reads leave to report, in read order. Each is reported when this is
/// dropped: its owner drops it holding no input frame and no PTY I/O lock
/// (see `OutputReport`), and a panic that unwinds past it still reports, so
/// no Final retirement is lost.
pub(super) struct OutputReports<'a> {
    state: &'a ServerState,
    reports: Vec<OutputReport>,
}

impl<'a> OutputReports<'a> {
    pub(super) fn new(state: &'a ServerState) -> Self {
        Self {
            state,
            reports: Vec::new(),
        }
    }

    fn push(&mut self, report: OutputReport) {
        self.reports.push(report);
    }
}

impl Drop for OutputReports<'_> {
    /// Records each diagnostic and retires the viewport attachments it
    /// affects.
    fn drop(&mut self) {
        for report in self.reports.drain(..) {
            match report {
                #[cfg(feature = "terminal-state-stream")]
                OutputReport::Degraded(degradation) => degradation.report(self.state),
                OutputReport::MutationStopped(stop) => stop.report(self.state),
            }
        }
    }
}

/// What one read degraded: a diagnostic, and for a viewport the attachments
/// it retires. Retiring takes the attach gate, which a conversation-fenced
/// stop holds while it waits for the input frame
/// (`complete_termination_barrier`). So a read applied under an input frame
/// reports only after that frame is released, never under it.
enum OutputReport {
    #[cfg(feature = "terminal-state-stream")]
    Degraded(OutputDegradation),
    MutationStopped(MutationStop),
}

#[cfg(feature = "terminal-state-stream")]
struct OutputDegradation {
    output_sequence: u64,
    history: Option<TerminalReplayError>,
    viewport: Option<ViewportFailure>,
}

#[cfg(feature = "terminal-state-stream")]
enum ViewportFailure {
    /// A terminal event could not be published.
    EventPublication,
    /// The terminal model degraded presentation after committed output.
    Presentation(TerminalPresentationDegradation),
    /// The viewport publication closed.
    Publication,
}

#[cfg(feature = "terminal-state-stream")]
impl OutputDegradation {
    fn report(self, state: &ServerState) {
        let output_sequence = self.output_sequence;
        if let Some(degradation) = self.history {
            let code = terminal_history_degradation_code(&degradation);
            state.diagnostics.record(
                RuntimeDiagnosticEvent::TerminalHistoryDegraded,
                RuntimeDiagnosticFields::terminal_presentation_degraded(code, output_sequence),
            );
            eprintln!(
                "hmux-runtime: cold terminal history disabled after {code}; preserving the provider and viewport attachment"
            );
        }
        match self.viewport {
            None => {}
            Some(ViewportFailure::EventPublication) => {
                let retired = state.retire_terminal_viewport_attachments(
                    "terminal event publication is unavailable",
                    ViewportRetirement::Retryable,
                );
                if retired > 0 {
                    eprintln!(
                        "hmux-runtime: retired {retired} viewport attachment(s) because terminal event publication is unavailable"
                    );
                }
            }
            Some(ViewportFailure::Presentation(degradation)) => {
                let code = terminal_presentation_degradation_code(degradation);
                state.diagnostics.record(
                    RuntimeDiagnosticEvent::TerminalPresentationDegraded,
                    RuntimeDiagnosticFields::terminal_presentation_degraded(code, output_sequence),
                );
                let retired = state.retire_terminal_viewport_attachments(
                    &format!("terminal presentation degraded after committed output ({code})"),
                    ViewportRetirement::Retryable,
                );
                eprintln!(
                    "hmux-runtime: terminal presentation degraded after committed output; retired {retired} viewport attachment(s) and preserved the provider"
                );
            }
            Some(ViewportFailure::Publication) => {
                let retired = state.retire_terminal_viewport_attachments(
                    "terminal viewport publication is unavailable",
                    // Final: mark_dirty only reports false once the publication
                    // is closed, poisoned, or its generation overflowed — none of
                    // which a reattach undoes.
                    ViewportRetirement::Final,
                );
                if retired > 0 {
                    eprintln!(
                        "hmux-runtime: retired {retired} viewport attachment(s) because publication is unavailable"
                    );
                }
            }
        }
    }
}

/// The terminal model stopped on one read.
struct MutationStop {
    output_sequence: u64,
    /// Why, for the viewport attachments it retires.
    #[cfg(feature = "terminal-state-stream")]
    cause: String,
}

impl MutationStop {
    fn report(self, state: &ServerState) {
        state.diagnostics.record(
            RuntimeDiagnosticEvent::TerminalPresentationDegraded,
            RuntimeDiagnosticFields::terminal_presentation_degraded(
                "terminal_mutation",
                self.output_sequence,
            ),
        );
        #[cfg(feature = "terminal-state-stream")]
        {
            let retired = state.retire_terminal_viewport_attachments(
                &format!("the terminal mutation authority stopped: {}", self.cause),
                // Final: the terminal model stays stopped for the rest of
                // this provider epoch, so a successor attach can never
                // receive a frame.
                ViewportRetirement::Final,
            );
            eprintln!(
                "hmux-runtime: terminal mutation authority stopped; retired {retired} viewport attachment(s), preserved the provider, and kept draining PTY output"
            );
        }
    }
}

/// Sleeps until the PTY has one of `events` or `wake` is raised, with no
/// timeout. Returns whether the PTY is ready; a raise is taken here.
fn poll_pty_or_wake(pty_fd: RawFd, events: libc::c_short, wake: &SelfPipe) -> io::Result<bool> {
    let mut descriptors = [
        libc::pollfd {
            fd: pty_fd,
            events,
            revents: 0,
        },
        libc::pollfd {
            fd: wake.read_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: descriptors points to two initialized pollfds for the duration
    // of the call.
    let result = unsafe { libc::poll(descriptors.as_mut_ptr(), 2, -1) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    if descriptors[1].revents != 0 {
        wake.clear();
    }
    Ok(descriptors[0].revents != 0)
}

fn flush_replies(writer: &mut pty_io::PtyIo) {
    if writer.flush_replies().is_err() {
        eprintln!(
            "hmux-runtime: terminal-generated PTY reply write failed; preserving the provider"
        );
    }
}
