#![cfg(feature = "terminal-state-stream")]

use hmux_host::local_protocol::SessionFence;
use hmux_host::terminal_replay::{
    TerminalCheckpoint, TerminalReplay, TerminalReplayError, TerminalReplayLimits, ViewProjection,
};
use std::time::{Duration, Instant};
use terminal_state_protocol::{ViewportFrame, terminal_state_record};

const HISTORY_ROWS: usize = 1_000_000;
const HOT_RESERVE_ROWS: u64 = 4_096;
const VIEWPORT_ROWS: u16 = 24;
const SOURCE_COLUMNS: u16 = 80;
const RESIZED_COLUMNS: u16 = SOURCE_COLUMNS - 1;
/// One frame at 60 Hz. Reported beside the measurements; the assertion compares
/// with the hot-tier baseline measured in the same run instead.
const INTERACTIVE_BUDGET: Duration = Duration::from_millis(16);
/// Hot rows alone: as much history as stays out of the cold tier.
const HOT_HISTORY_ROWS: usize = 4_000;
const RESIZE_SAMPLES: usize = 5;
/// Resizes timed together as one sample. A busy core cuts a running thread
/// every few milliseconds, about what one resize and its first frame cost, so
/// a sample of one would be decided by where the cuts fall. A sample many
/// times as long is cut in proportion to its work, on both sides alike.
const RESIZES_PER_SAMPLE: u32 = 16;
/// How many times the hot-tier baseline the million-row case may cost.
const COLD_HISTORY_COST_FACTOR: u32 = 3;
/// Absorbs timer granularity when both costs are a millisecond or less.
const COST_FLOOR: Duration = Duration::from_millis(2);

fn replay() -> TerminalReplay {
    TerminalReplay::new(
        SessionFence {
            workspace_id: "million-row-workspace".into(),
            session_id: "million-row-session".into(),
            runner_principal: "million-row-runner".into(),
            runner_instance: "million-row-runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "million-row-host-1".into(),
            terminal_epoch: "million-row-terminal-1".into(),
        },
        VIEWPORT_ROWS,
        SOURCE_COLUMNS,
        TerminalReplayLimits {
            max_history_logical_lines: HISTORY_ROWS,
            ..TerminalReplayLimits::default()
        },
    )
    .unwrap()
}

fn ingest_with_capacity_wait(replay: &mut TerminalReplay, bytes: &[u8], deadline: Instant) {
    loop {
        match replay.ingest_output(bytes) {
            Ok(ingested) => {
                assert_eq!(
                    ingested.history_degradation, None,
                    "the product cold-history tier degraded during ordinary ingest"
                );
                loop {
                    match replay.checkpoint() {
                        Ok(_) => return,
                        Err(
                            TerminalReplayError::HistoryStorageBackpressure { .. }
                            | TerminalReplayError::ColdHistoryRecoveryRequired,
                        ) => {
                            assert!(
                                Instant::now() < deadline,
                                "cold publication did not reconcile after PTY ingest"
                            );
                            std::thread::yield_now();
                        }
                        Err(error) => panic!("million-row history reconciliation failed: {error}"),
                    }
                }
            }
            Err(
                TerminalReplayError::HistoryStorageBackpressure { .. }
                | TerminalReplayError::ColdHistoryRecoveryRequired,
            ) => {
                assert!(
                    Instant::now() < deadline,
                    "cold publication did not release real PTY capacity"
                );
                std::thread::yield_now();
            }
            Err(error) => panic!("million-row PTY ingest failed: {error}"),
        }
    }
}

fn viewport_frame(record: &terminal_state_protocol::TerminalStateRecord) -> &ViewportFrame {
    match record.body.as_ref().unwrap() {
        terminal_state_record::Body::ViewportFrame(frame) => frame,
        _ => panic!("expected a complete viewport frame"),
    }
}

/// Writes `rows` rows of history, the last of them `tail`, and waits for the
/// cold tier to reconcile them.
fn fill(rows: usize, tail: &[u8], deadline: Instant) -> (TerminalReplay, TerminalCheckpoint) {
    const ROWS_PER_BATCH: usize = 4_096;

    let mut replay = replay();
    let full_batch = b"x\r\n".repeat(ROWS_PER_BATCH);
    let full_batches = (rows - 1) / ROWS_PER_BATCH;
    for _ in 0..full_batches {
        ingest_with_capacity_wait(&mut replay, &full_batch, deadline);
    }
    let remainder = rows - 1 - full_batches * ROWS_PER_BATCH;
    if remainder > 0 {
        ingest_with_capacity_wait(&mut replay, &b"x\r\n".repeat(remainder), deadline);
    }
    ingest_with_capacity_wait(&mut replay, tail, deadline);

    let checkpoint = loop {
        match replay.checkpoint() {
            Ok(checkpoint) => break checkpoint,
            Err(
                TerminalReplayError::HistoryStorageBackpressure { .. }
                | TerminalReplayError::ColdHistoryRecoveryRequired,
            ) => {
                assert!(
                    Instant::now() < deadline,
                    "the history did not reach a complete root"
                );
                std::thread::yield_now();
            }
            Err(error) => panic!("history checkpoint failed: {error}"),
        }
    };
    (replay, checkpoint)
}

/// One replay and its attached view, resized back and forth between two
/// widths. A sample is `RESIZES_PER_SAMPLE` canonical resizes, each with its
/// first complete product frame, and reads as the cost of one of them.
struct ResizeProbe {
    label: &'static str,
    replay: TerminalReplay,
    projection: ViewProjection,
    resizes: u32,
    samples: Vec<Duration>,
}

impl ResizeProbe {
    fn new(label: &'static str, mut replay: TerminalReplay) -> Self {
        let projection = replay.attach_view_projection().unwrap();
        Self {
            label,
            replay,
            projection,
            resizes: 0,
            samples: Vec::with_capacity(RESIZE_SAMPLES),
        }
    }

    fn sample(&mut self) {
        let Self {
            label,
            replay,
            projection,
            resizes,
            samples,
        } = self;
        // The resize, the source capture, the row projection and the record's
        // finish, summed over the sample.
        let mut phases = [Duration::ZERO; 4];
        for _ in 0..RESIZES_PER_SAMPLE {
            let columns = if *resizes % 2 == 0 {
                RESIZED_COLUMNS
            } else {
                SOURCE_COLUMNS
            };
            let before_revision = replay.current_terminal_state_revision();
            let output_seq = replay.current_output_seq();
            let started = Instant::now();
            replay.resize(VIEWPORT_ROWS, columns).unwrap();
            let resized_at = Instant::now();
            let request = projection.capture_request().unwrap();
            let source = replay
                .capture_viewport_source(&[request], usize::MAX)
                .unwrap();
            let source_captured_at = Instant::now();
            let captured = source
                .capture_latest_viewport_frame(projection)
                .unwrap()
                .expect("the resized generation must publish one complete first frame");
            let rows_projected_at = Instant::now();
            let record = captured.finish().unwrap();
            phases[0] += resized_at.duration_since(started);
            phases[1] += source_captured_at.duration_since(resized_at);
            phases[2] += rows_projected_at.duration_since(source_captured_at);
            phases[3] += rows_projected_at.elapsed();
            *resizes += 1;

            let frame = viewport_frame(&record);
            assert_eq!(record.through_output_seq, output_seq);
            assert_eq!(record.state_revision, before_revision + 1);
            assert_eq!(frame.canonical_columns, u32::from(columns));
            assert_eq!(frame.viewport_rows, u32::from(VIEWPORT_ROWS));
            assert_eq!(frame.rows.len(), usize::from(VIEWPORT_ROWS));
            assert!(frame.follow_tail);
            assert!(
                frame.has_more_before,
                "{label}: the retained prefix vanished"
            );
        }
        let phases = phases.map(|phase| phase / RESIZES_PER_SAMPLE);
        let one_resize = phases.iter().sum::<Duration>();
        eprintln!(
            "{label} sample={} per resize: resize={:?} source_capture={:?} \
             row_projection={:?} finish={:?} resize_and_first_frame={one_resize:?}",
            samples.len(),
            phases[0],
            phases[1],
            phases[2],
            phases[3],
        );
        samples.push(one_resize);
    }

    fn fastest(&self) -> Duration {
        *self.samples.iter().min().unwrap()
    }
}

/// A million rows of history make a resize and its first frame cost what the
/// hot rows alone cost: the cold tier stays out of the interactive path.
///
/// Both costs are measured here, on this machine, in this run, so the claim
/// holds on a slow or busy runner. Each side takes the fastest of several
/// samples, so a stall of this thread does not decide it. A resize that walked
/// the cold history would cost hundreds of times the hot-tier baseline.
#[test]
fn million_row_cold_history_resize_and_first_frame_cost_what_the_hot_rows_alone_cost() {
    let setup_started = Instant::now();
    let deadline = setup_started + Duration::from_secs(180);

    let (hot_only, hot_checkpoint) = fill(HOT_HISTORY_ROWS, b"HOT_ROW_TAIL", deadline);
    assert!(
        hot_checkpoint.cold_history.is_none(),
        "the baseline must not reach the cold tier: {:?}",
        hot_checkpoint.cold_history
    );
    let (million, checkpoint) = fill(HISTORY_ROWS, b"MILLION_ROW_TAIL", deadline);
    let cold = checkpoint
        .cold_history
        .expect("one million rows must cross the product cold-history tier");
    assert!(
        cold.end_logical_line_id
            >= u64::try_from(HISTORY_ROWS)
                .unwrap()
                .saturating_sub(HOT_RESERVE_ROWS + u64::from(VIEWPORT_ROWS)),
        "older rows were not retained in the native cold root: {cold:?}"
    );
    eprintln!(
        "million_row_setup={:?} cold_end={}",
        setup_started.elapsed(),
        cold.end_logical_line_id
    );

    // The two replays take turns, so a runner that grows busier or quieter
    // during the test changes both alike.
    let mut hot_only = ResizeProbe::new("hot_only", hot_only);
    let mut million = ResizeProbe::new("million_row", million);
    for _ in 0..RESIZE_SAMPLES {
        hot_only.sample();
        million.sample();
    }
    let hot_only = hot_only.fastest();
    let million = million.fastest();
    let allowed = hot_only * COLD_HISTORY_COST_FACTOR + COST_FLOOR;
    eprintln!(
        "resize_and_first_frame per resize, fastest sample: hot_only={hot_only:?} million_row={million:?} \
         allowed={allowed:?} interactive_budget={INTERACTIVE_BUDGET:?}"
    );
    assert!(
        million <= allowed,
        "a million rows of cold history made the canonical resize and its first complete \
         frame take {million:?}, against {hot_only:?} for the hot rows alone (allowed {allowed:?})"
    );
}
