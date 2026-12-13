use hmux_client::{
    ClientError, ConnectionRecord, FrameHold, TerminalSurfaceAccess, TerminalSurfaceAttachment,
};
use serde::Deserialize;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How often a pane nobody can see gets a new picture.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

/// How often a pane on screen does while the person works in another one. The
/// WebView paints one such pane every 200 ms at most (frameBudgetScheduler.ts):
/// frames that come a little slower always find that slot free.
const BACKGROUND_FRAME_INTERVAL: Duration = Duration::from_millis(225);

/// How long after a pane sends something its frames go at once again: they
/// answer it, as the first picture at a new size answers a resize.
const ANSWER_WINDOW: Duration = Duration::from_secs(1);

/// The clock all paced panes share, so their frames reach the WebView
/// together once per interval instead of once per pane.
static FRAME_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When a pane's frames may cross IPC. A paced pane takes one frame per tick
/// of the shared clock. On screen, output after a quiet tick goes at once, so
/// only a pane that keeps drawing waits; a hidden one always takes the tick.
/// The client drops the frames in between, so nothing is decoded that no one
/// would see.
#[derive(Debug)]
pub(crate) struct FramePace {
    /// Not on screen for as long as the attachment lasts.
    hidden: bool,
    state: Mutex<FramePaceState>,
}

impl FrameHold for FramePace {
    fn due(&self) -> Instant {
        *FRAME_CLOCK + self.due_at(FRAME_CLOCK.elapsed())
    }

    /// The person came to the pane, or it just sent something.
    fn is_over(&self) -> bool {
        self.interval(&self.state(), FRAME_CLOCK.elapsed())
            .is_none()
    }
}

#[derive(Debug, Default)]
struct FramePaceState {
    /// On screen, while the person works in another pane.
    background: bool,
    /// The tick the last frame took.
    taken: Option<u128>,
    /// On the shared clock, the end of the last answer window.
    answers_until: Duration,
}

impl FramePace {
    fn new(hidden: bool) -> Arc<Self> {
        Arc::new(Self {
            hidden,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, FramePaceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How often a frame may go at `elapsed`, or nothing to wait for.
    fn interval(&self, state: &FramePaceState, elapsed: Duration) -> Option<Duration> {
        if self.hidden {
            Some(HIDDEN_FRAME_INTERVAL)
        } else if state.background && elapsed >= state.answers_until {
            Some(BACKGROUND_FRAME_INTERVAL)
        } else {
            None
        }
    }

    /// When a frame whose wait begins at `elapsed` may go, both on the shared
    /// clock, and takes that tick for it.
    fn due_at(&self, elapsed: Duration) -> Duration {
        let mut state = self.state();
        let Some(interval) = self.interval(&state, elapsed) else {
            return elapsed;
        };
        let tick = elapsed.as_nanos() / interval.as_nanos();
        if !self.hidden && state.taken.is_none_or(|taken| taken < tick) {
            state.taken = Some(tick);
            return elapsed;
        }
        state.taken = Some(tick + 1);
        let into_tick = elapsed.as_nanos() % interval.as_nanos();
        elapsed + interval - Duration::from_nanos(into_tick as u64)
    }
}

/// Parses the UI's requested terminal authority once at the IPC boundary.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestedTerminalSurfaceAccess {
    /// Follows the agent's state without seeing its screen: a read-only
    /// attachment that delivers control records only.
    Semantic,
    /// Keeps the picture of a pane nobody can see: a read-only attachment
    /// that delivers the newest frame once per interval.
    Hidden,
    ReadOnly,
    Writer,
}

impl RequestedTerminalSurfaceAccess {
    pub(crate) fn surface_access(self) -> TerminalSurfaceAccess {
        match self {
            Self::Semantic | Self::Hidden | Self::ReadOnly => TerminalSurfaceAccess::ReadOnly,
            Self::Writer => TerminalSurfaceAccess::Writer,
        }
    }

    pub(crate) fn delivery(self) -> StructuredTerminalDelivery {
        match self {
            Self::Semantic => StructuredTerminalDelivery::Control,
            Self::Hidden | Self::ReadOnly | Self::Writer => {
                StructuredTerminalDelivery::Viewport(FramePace::new(self == Self::Hidden))
            }
        }
    }
}

/// Which of a structured attachment's records reach its WebView, and when.
/// Every platform adapter reads through this, so the rule has one owner.
/// Clones share their pace.
#[derive(Clone, Debug)]
pub(crate) enum StructuredTerminalDelivery {
    /// Terminal and control records, for a pane that presents the viewport.
    /// Only its frames are paced: no other record ever waits.
    Viewport(Arc<FramePace>),
    /// Control records only. Terminal records are still applied by the
    /// client, which keeps semantic state ordered, but never cross IPC.
    Control,
}

impl StructuredTerminalDelivery {
    /// The attach-time terminal records this delivery forwards.
    pub(crate) fn initial_terminal_records<'a>(
        &self,
        surface: &'a TerminalSurfaceAttachment,
    ) -> &'a [Vec<u8>] {
        match self {
            Self::Viewport(_) => surface.initial_delivery_records(),
            Self::Control => &[],
        }
    }

    /// The person works in another pane, or is back in this one.
    pub(crate) fn set_background(&self, background: bool) {
        if let Self::Viewport(pace) = self {
            pace.state().background = background;
        }
    }

    /// The pane sent the Host something.
    pub(crate) fn expect_answer(&self) {
        if let Self::Viewport(pace) = self {
            pace.state().answers_until = FRAME_CLOCK.elapsed() + ANSWER_WINDOW;
        }
    }

    /// Blocks for the next record this delivery forwards.
    pub(crate) fn read(
        &self,
        surface: &mut TerminalSurfaceAttachment,
    ) -> Result<ConnectionRecord, ClientError> {
        match self {
            Self::Viewport(pace) => surface.read_held_delivery_record(&**pace),
            Self::Control => surface.read_control_record().map(ConnectionRecord::Control),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn on_screen(background: bool) -> Arc<FramePace> {
        let pace = FramePace::new(false);
        pace.state().background = background;
        pace
    }

    #[test]
    fn parses_exact_surface_authority_at_the_ipc_boundary() {
        let parse = |value: &str| serde_json::from_str::<RequestedTerminalSurfaceAccess>(value);
        let cases = [
            ("\"semantic\"", TerminalSurfaceAccess::ReadOnly, None),
            ("\"hidden\"", TerminalSurfaceAccess::ReadOnly, Some(true)),
            (
                "\"read_only\"",
                TerminalSurfaceAccess::ReadOnly,
                Some(false),
            ),
            ("\"writer\"", TerminalSurfaceAccess::Writer, Some(false)),
        ];
        for (wire, access, hidden) in cases {
            let requested = parse(wire).expect("a known access must parse");
            assert_eq!(requested.surface_access(), access, "{wire}");
            let delivered = match requested.delivery() {
                StructuredTerminalDelivery::Viewport(pace) => Some(pace.hidden),
                StructuredTerminalDelivery::Control => None,
            };
            assert_eq!(delivered, hidden, "{wire}");
        }
        assert!(parse("\"observer\"").is_err());
    }

    #[test]
    fn a_pane_the_person_works_in_never_waits() {
        let pace = on_screen(false);
        for elapsed in [ms(4_000), ms(4_001), ms(4_002)] {
            assert_eq!(pace.due_at(elapsed), elapsed);
        }
    }

    #[test]
    fn a_background_pane_takes_one_frame_per_tick_and_the_first_at_once() {
        let pace = on_screen(true);
        // Its ticks are at 900, 1125, 1350, 1575 and 1800.
        assert_eq!(pace.due_at(ms(910)), ms(910), "output after a quiet tick");
        assert_eq!(pace.due_at(ms(940)), ms(1_125), "steady output waits");
        // That frame took the tick at 1125.
        assert_eq!(pace.due_at(ms(1_130)), ms(1_350));
        // Another record ended a wait early: the next frame keeps its tick.
        assert_eq!(pace.due_at(ms(1_140)), ms(1_350));
        assert_eq!(pace.due_at(ms(1_900)), ms(1_900), "quiet again since 1350");
    }

    #[test]
    fn hidden_panes_share_their_ticks_whatever_the_window_says() {
        for start in [ms(3_001), ms(3_400), ms(3_900)] {
            let pace = FramePace::new(true);
            StructuredTerminalDelivery::Viewport(Arc::clone(&pace)).set_background(false);
            assert_eq!(pace.due_at(start), ms(4_000));
            assert!(!pace.is_over());
        }
        // A frame that arrives on a tick waits for the next one.
        assert_eq!(FramePace::new(true).due_at(ms(4_000)), ms(5_000));
    }

    #[test]
    fn frames_that_answer_the_pane_go_at_once() {
        let pace = on_screen(true);
        pace.due_at(ms(2_000));
        pace.state().answers_until = ms(3_005);
        for elapsed in [ms(2_010), ms(2_020), ms(3_004)] {
            assert_eq!(pace.due_at(elapsed), elapsed);
        }
        assert_eq!(pace.due_at(ms(3_006)), ms(3_006));
        assert_eq!(pace.due_at(ms(3_010)), ms(3_150));
    }

    #[test]
    fn the_reader_follows_what_the_window_and_the_upstream_say() {
        let delivery = RequestedTerminalSurfaceAccess::Writer.delivery();
        let reader = delivery.clone();
        let StructuredTerminalDelivery::Viewport(pace) = &reader else {
            panic!("a writer presents the viewport");
        };
        assert!(pace.is_over());
        delivery.set_background(true);
        assert!(!pace.is_over());
        delivery.expect_answer();
        assert!(pace.is_over());
        pace.state().answers_until = Duration::ZERO;
        assert!(!pace.is_over());
        delivery.set_background(false);
        assert!(pace.is_over());
    }
}
