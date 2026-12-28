use hmux_client::{
    ClientError, ConnectionInterrupt, ConnectionRecord, FrameHold, LocalConnection,
    TerminalSurfaceAccess, TerminalSurfaceAttachment, TerminalSurfaceDetachHandle,
    TerminalUpstreamHandles,
};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// How often a pane nobody can see gets a new picture.
const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);

/// How often one of the panes on screen that nobody works in does. The
/// WebView paints one such pane every 200 ms at most (frameBudgetScheduler.ts):
/// frames that come a little slower always find that slot free.
const BACKGROUND_TURN: Duration = Duration::from_millis(225);

/// How long after a pane sends something its frames go at once again: they
/// answer it, as the first picture at a new size answers a resize.
const ANSWER_WINDOW: Duration = Duration::from_secs(1);

/// The clock every pace counts on. Hidden panes share its ticks, so their
/// frames reach the WebView together instead of once per pane.
static FRAME_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The turns of one WebView's background panes. It paints them one at a time,
/// so one frame per turn is all it can show, whoever it comes from. Holds the
/// turns that are taken and not over.
#[derive(Debug, Default)]
struct BackgroundTurns(Mutex<BTreeSet<Duration>>);

impl BackgroundTurns {
    /// The turns of the WebView `webview`, for as long as a pane has them.
    fn of(webview: &str) -> Arc<Self> {
        static WEBVIEWS: LazyLock<Mutex<HashMap<String, Weak<BackgroundTurns>>>> =
            LazyLock::new(Mutex::default);
        let mut webviews = WEBVIEWS.lock().unwrap_or_else(PoisonError::into_inner);
        webviews.retain(|_, turns| turns.strong_count() > 0);
        if let Some(turns) = webviews.get(webview).and_then(Weak::upgrade) {
            return turns;
        }
        let turns = Arc::new(Self::default());
        webviews.insert(webview.to_string(), Arc::downgrade(&turns));
        turns
    }

    /// Takes the next free turn at or after `elapsed`.
    fn take(&self, elapsed: Duration) -> Duration {
        let mut taken = self.taken();
        taken.retain(|other| *other + BACKGROUND_TURN > elapsed);
        let mut turn = elapsed;
        for other in taken.iter() {
            if turn + BACKGROUND_TURN <= *other {
                break;
            }
            turn = *other + BACKGROUND_TURN;
        }
        taken.insert(turn);
        turn
    }

    fn give_back(&self, turn: Duration) {
        self.taken().remove(&turn);
    }

    fn taken(&self) -> MutexGuard<'_, BTreeSet<Duration>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// When a pane's frames may cross IPC. A hidden pane's go with the ticks of
/// the shared clock. The panes on screen that nobody works in take turns:
/// output after a pause takes the next free one, which is at once unless other
/// panes keep drawing. The client drops the frames in between, so nothing is
/// decoded that no one would see.
#[derive(Debug)]
pub(crate) struct FramePace {
    /// Not on screen for as long as the attachment lasts.
    hidden: bool,
    turns: Arc<BackgroundTurns>,
    state: Mutex<FramePaceState>,
}

#[derive(Debug, Default)]
struct FramePaceState {
    /// On screen, while the person works in another pane.
    background: bool,
    /// The last turn this pane took. Until it comes, it is still the pane's.
    turn: Option<Duration>,
    /// On the shared clock, the end of the last answer window.
    answers_until: Duration,
}

impl FramePaceState {
    fn is_paced(&self, elapsed: Duration) -> bool {
        self.background && elapsed >= self.answers_until
    }
}

impl FramePace {
    fn new(hidden: bool, turns: Arc<BackgroundTurns>) -> Arc<Self> {
        Arc::new(Self {
            hidden,
            turns,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, FramePaceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// When a frame whose wait begins at `elapsed` may go, both on the shared
    /// clock.
    fn due_at(&self, elapsed: Duration) -> Duration {
        if self.hidden {
            let into_tick = elapsed.as_nanos() % HIDDEN_FRAME_INTERVAL.as_nanos();
            return elapsed + HIDDEN_FRAME_INTERVAL - Duration::from_nanos(into_tick as u64);
        }
        let mut state = self.state();
        if !state.is_paced(elapsed) {
            return elapsed;
        }
        // Another record can end a wait early. The turn is then still to come.
        let turn = state
            .turn
            .filter(|turn| *turn > elapsed)
            .unwrap_or_else(|| self.turns.take(elapsed));
        state.turn = Some(turn);
        turn
    }
}

/// A pane that detaches leaves no gap behind: the others would wait through
/// the turns of every pane that went with a Space.
impl Drop for FramePace {
    fn drop(&mut self) {
        if let Some(turn) = self.state().turn {
            self.turns.give_back(turn);
        }
    }
}

impl FrameHold for FramePace {
    fn due(&self) -> Instant {
        *FRAME_CLOCK + self.due_at(FRAME_CLOCK.elapsed())
    }

    /// The person came to the pane, or it just sent something.
    fn is_over(&self) -> bool {
        !self.hidden && !self.state().is_paced(FRAME_CLOCK.elapsed())
    }
}

/// Parses the UI's requested terminal authority once at the IPC boundary.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RequestedTerminalSurfaceAccess {
    /// Follows the agent's state without seeing its screen: a read-only
    /// attachment that delivers control records only.
    Semantic,
    /// Follows a terminal whose view is released: a read-only attachment that
    /// delivers its first frame, which says where its events begin, and after
    /// it every record but the frames.
    Alerts,
    /// Keeps the picture of a pane nobody can see: a read-only attachment
    /// that delivers the newest frame once per interval.
    Hidden,
    ReadOnly,
    Writer,
}

impl RequestedTerminalSurfaceAccess {
    /// Local and SSH catalogs both describe the exact generation being opened.
    pub(crate) fn runtime_state_options(
        self,
        capabilities: &[String],
    ) -> Option<hmux_client::ConnectionOptions> {
        use hmux_session_protocol::{
            AGENT_RUNTIME_STATE_ONLY_CAPABILITY, PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
        };
        (self == Self::Semantic
            && capabilities
                .iter()
                .any(|c| c == AGENT_RUNTIME_STATE_ONLY_CAPABILITY))
        .then(|| {
            hmux_client::ConnectionOptions::runtime_state_only().with_optional_capabilities(&[
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            ])
        })
    }

    pub(crate) fn connect_runtime_state<E>(
        self,
        capabilities: &[String],
        connect: impl FnOnce(hmux_client::ConnectionOptions) -> Result<LocalConnection, E>,
        client_error: impl Fn(&E) -> Option<&ClientError>,
    ) -> Result<Option<LocalConnection>, E> {
        let Some(options) = self.runtime_state_options(capabilities) else {
            return Ok(None);
        };
        match connect(options) {
            Ok(connection) => Ok(Some(connection)),
            // Older gateways list the Host's capabilities verbatim, then
            // omit the unsupported delivery mode from their own HelloAck.
            Err(error)
                if matches!(
                    client_error(&error),
                    Some(ClientError::MissingCapability {
                        capability: hmux_session_protocol::AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
                    })
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn surface_access(self) -> TerminalSurfaceAccess {
        match self {
            Self::Semantic | Self::Alerts | Self::Hidden | Self::ReadOnly => {
                TerminalSurfaceAccess::ReadOnly
            }
            Self::Writer => TerminalSurfaceAccess::Writer,
        }
    }

    fn wants_exit_tail(self) -> bool {
        // Hidden and alerts are fresh observers at the tail. A scrolled
        // writer stays attached when its Space leaves the screen.
        self == Self::Writer
    }

    pub(crate) fn surface_options(self) -> hmux_client::ConnectionOptions {
        let options = TerminalSurfaceAttachment::connection_options(self.surface_access(), None);
        if self.wants_exit_tail() {
            options.with_terminal_exit_tail()
        } else {
            options
        }
    }

    /// What reaches the WebView named `webview` through this access.
    pub(crate) fn delivery(self, webview: &str) -> StructuredTerminalDelivery {
        match self {
            Self::Semantic => StructuredTerminalDelivery::Control,
            Self::Alerts => StructuredTerminalDelivery::Alerts,
            Self::Hidden | Self::ReadOnly | Self::Writer => StructuredTerminalDelivery::Viewport(
                FramePace::new(self == Self::Hidden, BackgroundTurns::of(webview)),
            ),
        }
    }
}

/// Both kinds of stream use the same pull, interruption and detach lifecycle.
pub(crate) enum AttachedStream {
    Viewport(Box<TerminalSurfaceAttachment>),
    RuntimeState(Box<LocalConnection>),
}

impl AttachedStream {
    pub(crate) fn position(&self) -> (String, u64, u64) {
        match self {
            Self::Viewport(view) => {
                let frame = view.current_frame();
                (
                    frame.terminal_epoch().to_string(),
                    frame.through_output_seq(),
                    frame.state_revision(),
                )
            }
            Self::RuntimeState(connection) => {
                // HelloAck commits the attachment. No terminal revision exists.
                let ack = connection.hello_ack();
                (
                    ack.actual_fence.terminal_epoch.clone(),
                    ack.current_output_seq,
                    0,
                )
            }
        }
    }

    pub(crate) fn selected_capabilities(&self) -> &[String] {
        match self {
            Self::Viewport(view) => view.selected_capabilities(),
            Self::RuntimeState(connection) => &connection.hello_ack().selected_capabilities,
        }
    }

    pub(crate) fn upstream_handles(&self) -> TerminalUpstreamHandles {
        match self {
            Self::Viewport(view) => view.upstream_handles(),
            Self::RuntimeState(connection) => connection.terminal_upstream_handles(),
        }
    }

    pub(crate) fn interrupt_handle(&self) -> Result<ConnectionInterrupt, ClientError> {
        match self {
            Self::Viewport(view) => view.interrupt_handle(),
            Self::RuntimeState(connection) => connection.interrupt_handle(),
        }
    }

    pub(crate) fn detach_handle(&self) -> TerminalSurfaceDetachHandle {
        match self {
            Self::Viewport(view) => view.detach_handle(),
            Self::RuntimeState(connection) => connection.terminal_surface_detach_handle(),
        }
    }

    pub(crate) fn detach(self) -> Result<(), ClientError> {
        match self {
            Self::Viewport(view) => view.detach(),
            Self::RuntimeState(mut connection) => connection.detach("terminal_surface_detach"),
        }
    }

    pub(crate) fn detach_confirmed(self, timeout: Duration) -> Result<(), ClientError> {
        match self {
            Self::Viewport(view) => view.detach_confirmed(timeout),
            Self::RuntimeState(mut connection) => {
                connection.detach_confirmed("terminal_surface_detach", timeout)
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
    /// The attach-time records, then every record but the frames.
    Alerts,
    /// Control records only. On older Hosts the client still applies
    /// viewport frames locally to keep the semantic records ordered.
    Control,
}

impl StructuredTerminalDelivery {
    /// The attach-time terminal records this delivery forwards.
    pub(crate) fn initial_terminal_records<'a>(
        &self,
        surface: &'a TerminalSurfaceAttachment,
    ) -> &'a [Vec<u8>] {
        match self {
            Self::Viewport(_) | Self::Alerts => surface.initial_delivery_records(),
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
        stream: &mut AttachedStream,
    ) -> Result<ConnectionRecord, ClientError> {
        let surface = match stream {
            AttachedStream::Viewport(view) => view,
            AttachedStream::RuntimeState(connection) => return connection.read_record(),
        };
        match self {
            Self::Viewport(pace) => surface.read_held_delivery_record(&**pace),
            Self::Alerts => surface.read_delivery_record_without_frames(),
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

    fn background_pane(turns: &Arc<BackgroundTurns>) -> Arc<FramePace> {
        let pace = FramePace::new(false, Arc::clone(turns));
        pace.state().background = true;
        pace
    }

    #[test]
    fn only_semantic_access_requests_state_only_from_an_advertising_host() {
        use RequestedTerminalSurfaceAccess::*;
        let capabilities = ["agent_runtime_state_only_v1".to_owned()];
        assert!(Semantic.runtime_state_options(&capabilities).is_some());
        assert!(Semantic.runtime_state_options(&[]).is_none());
        for access in [ReadOnly, Alerts, Hidden, Writer] {
            assert!(access.runtime_state_options(&capabilities).is_none());
        }
    }

    #[test]
    fn only_the_writer_can_have_a_pinned_view_to_restore_at_exit() {
        use RequestedTerminalSurfaceAccess::*;
        assert!(Writer.wants_exit_tail());
        for access in [Hidden, Alerts, ReadOnly, Semantic] {
            assert!(!access.wants_exit_tail());
        }
    }

    #[test]
    fn parses_exact_surface_authority_at_the_ipc_boundary() {
        let parse = |value: &str| serde_json::from_str::<RequestedTerminalSurfaceAccess>(value);
        let cases = [
            ("\"semantic\"", TerminalSurfaceAccess::ReadOnly, None),
            ("\"alerts\"", TerminalSurfaceAccess::ReadOnly, None),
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
            let delivered = match requested.delivery("webview") {
                StructuredTerminalDelivery::Viewport(pace) => Some(pace.hidden),
                StructuredTerminalDelivery::Alerts | StructuredTerminalDelivery::Control => None,
            };
            assert_eq!(delivered, hidden, "{wire}");
        }
        assert!(parse("\"observer\"").is_err());
    }

    #[test]
    fn a_pane_the_person_works_in_never_waits() {
        let turns = Arc::default();
        let pace = FramePace::new(false, Arc::clone(&turns));
        let other = background_pane(&turns);
        other.due_at(ms(3_999));
        for elapsed in [ms(4_000), ms(4_001), ms(4_002)] {
            assert_eq!(pace.due_at(elapsed), elapsed);
        }
    }

    #[test]
    fn a_background_pane_alone_shows_output_after_a_pause_at_once() {
        let pace = background_pane(&Arc::default());
        assert_eq!(pace.due_at(ms(1_000)), ms(1_000));
        assert_eq!(pace.due_at(ms(1_030)), ms(1_225), "steady output waits");
        // Another record ended that wait early: the turn is still to come.
        assert_eq!(pace.due_at(ms(1_040)), ms(1_225));
        assert_eq!(pace.due_at(ms(1_230)), ms(1_450));
        assert_eq!(pace.due_at(ms(2_000)), ms(2_000), "a pause again");
    }

    #[test]
    fn background_panes_of_one_webview_take_turns() {
        let turns = Arc::default();
        let panes = [(); 3].map(|()| background_pane(&turns));
        let drawn = |elapsed| panes.each_ref().map(|pane| pane.due_at(ms(elapsed)));
        assert_eq!(drawn(1_000), [ms(1_000), ms(1_225), ms(1_450)]);
        // The first pane drew on; the others still have their turns.
        assert_eq!(drawn(1_010), [ms(1_675), ms(1_225), ms(1_450)]);
        assert_eq!(panes[1].due_at(ms(1_230)), ms(1_900));
    }

    #[test]
    fn a_pane_that_detaches_gives_its_turn_back() {
        let turns = Arc::default();
        let [first, gone, last, next] = [(); 4].map(|()| background_pane(&turns));
        for pane in [&first, &gone, &last] {
            pane.due_at(ms(1_000));
        }
        drop(gone);
        assert_eq!(next.due_at(ms(1_010)), ms(1_225), "the turn it had");
        assert_eq!(last.due_at(ms(1_010)), ms(1_450));
        assert_eq!(first.due_at(ms(1_010)), ms(1_675));
    }

    #[test]
    fn webviews_have_turns_of_their_own_while_they_have_panes() {
        let first = BackgroundTurns::of("turns-a");
        assert!(Arc::ptr_eq(&first, &BackgroundTurns::of("turns-a")));
        assert!(!Arc::ptr_eq(&first, &BackgroundTurns::of("turns-b")));
        first.take(ms(5_000));
        drop(first);
        assert_eq!(BackgroundTurns::of("turns-a").take(ms(1)), ms(1));
    }

    #[test]
    fn hidden_panes_share_the_ticks_whatever_the_window_says() {
        for start in [ms(3_001), ms(3_400), ms(3_999)] {
            let pace = FramePace::new(true, Arc::default());
            StructuredTerminalDelivery::Viewport(Arc::clone(&pace)).set_background(false);
            assert_eq!(pace.due_at(start), ms(4_000));
            assert!(!pace.is_over());
        }
        // A frame that arrives on a tick waits for the next one.
        let pace = FramePace::new(true, Arc::default());
        assert_eq!(pace.due_at(ms(4_000)), ms(5_000));
    }

    #[test]
    fn frames_that_answer_the_pane_go_at_once() {
        let pace = background_pane(&Arc::default());
        pace.due_at(ms(2_000));
        pace.state().answers_until = ms(2_100);
        for elapsed in [ms(2_010), ms(2_020), ms(2_099)] {
            assert_eq!(pace.due_at(elapsed), elapsed);
        }
        assert_eq!(pace.due_at(ms(2_100)), ms(2_225));
    }

    #[test]
    fn the_reader_follows_what_the_window_and_the_upstream_say() {
        let delivery = RequestedTerminalSurfaceAccess::Writer.delivery("webview");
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
