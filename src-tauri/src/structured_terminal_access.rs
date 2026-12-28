use hmux_client::{
    ClientError, ConnectionInterrupt, ConnectionRecord, FrameHold, LocalConnection,
    TerminalSurfaceAccess, TerminalSurfaceAttachment, TerminalSurfaceDetachHandle,
    TerminalUpstreamHandles,
};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// How often a hidden pane gets a picture from a Host without state-only delivery.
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
    /// Follows a hidden pane without pictures. Older Hosts and gateways
    /// deliver a read-only viewport at the hidden frame interval.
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
            AGENT_IDENTITY_PROJECTION_CAPABILITY, AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
            PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY, WORKING_DIRECTORY_FRAME_CAPABILITY,
        };
        (matches!(self, Self::Semantic | Self::Hidden)
            && capabilities
                .iter()
                .any(|c| c == AGENT_RUNTIME_STATE_ONLY_CAPABILITY))
        .then(|| {
            let mut projections = vec![
                PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
                PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            ];
            if self == Self::Hidden {
                // Keep the same session facts the pane gets from a viewport.
                projections.extend([
                    AGENT_IDENTITY_PROJECTION_CAPABILITY,
                    WORKING_DIRECTORY_FRAME_CAPABILITY,
                ]);
            }
            hmux_client::ConnectionOptions::runtime_state_only()
                .with_optional_capabilities(&projections)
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

    /// What a viewport stream forwards to the WebView for this access.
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
    pub(crate) fn delivery(
        &self,
        access: RequestedTerminalSurfaceAccess,
        webview: &str,
    ) -> StructuredTerminalDelivery {
        match self {
            Self::RuntimeState(_) => StructuredTerminalDelivery::Control,
            Self::Viewport(_) => access.delivery(webview),
        }
    }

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
    use hmux_session_protocol::transport::memory::MemoryEndpoint;
    use hmux_session_protocol::{FrameBody, FrameCodec, FrameLimits, WireFrame};

    use hmux_session_protocol::{
        AGENT_RUNTIME_STATE_CAPABILITY, AGENT_RUNTIME_STATE_ONLY_CAPABILITY, PROTOCOL_V1,
        PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    };

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn background_pane(turns: &Arc<BackgroundTurns>) -> Arc<FramePace> {
        let pace = FramePace::new(false, Arc::clone(turns));
        pace.state().background = true;
        pace
    }

    #[test]
    fn semantic_and_hidden_access_request_state_only_from_an_advertising_host() {
        use RequestedTerminalSurfaceAccess::*;
        let capabilities = ["agent_runtime_state_only_v1".to_owned()];
        for access in [Semantic, Hidden] {
            assert!(access.runtime_state_options(&capabilities).is_some());
            assert!(access.runtime_state_options(&[]).is_none());
        }
        for access in [ReadOnly, Alerts, Writer] {
            assert!(access.runtime_state_options(&capabilities).is_none());
        }
    }

    fn send(host: &mut MemoryEndpoint, frame_id: u64, body: FrameBody) {
        use hmux_client::transport::FrameWriter;
        let frame = WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id,
            body,
        };
        let codec = FrameCodec::new(FrameLimits::default());
        host.write_frame(&codec.encode(&frame).unwrap()).unwrap();
    }

    // Local managed Hosts (Unix and Windows) and the SSH gateway all confirm
    // the catalog's offer in this handshake. An older gateway can omit it.
    fn connect_hidden(
        advertised: &[String],
        selected: &[&str],
    ) -> (Option<LocalConnection>, MemoryEndpoint) {
        use hmux_client::transport::{AttachedTransport, FrameReader, TransportInterrupt};
        use hmux_session_protocol::{
            AuthorizationPosture, Hello, HelloAck, LifecycleState, ProcessProof, SessionFence,
        };

        #[derive(Debug)]
        struct Noop;
        impl TransportInterrupt for Noop {
            fn interrupt(&self) {}
        }

        let (reader, mut host) = MemoryEndpoint::pair();
        let (writer, mut requests) = MemoryEndpoint::pair();
        let transport =
            AttachedTransport::relayed(Box::new(reader), Box::new(writer), Arc::new(Noop));
        let fence = SessionFence {
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runner_principal: "runner".into(),
            runner_instance: "instance".into(),
            channel_epoch: 1,
            host_instance_id: "host".into(),
            terminal_epoch: "epoch".into(),
        };
        let ack = HelloAck {
            selected_version: PROTOCOL_V1,
            selected_capabilities: selected.iter().copied().map(str::to_owned).collect(),
            actual_fence: fence.clone(),
            host_build_version: "test".into(),
            lifecycle: LifecycleState::Observing,
            host_process: ProcessProof {
                process_id: 10,
                start_marker: "host-start".into(),
            },
            provider_process: None,
            earliest_retained_output_seq: 1,
            current_output_seq: 1,
            controller_generation: 1,
            authorization_posture: AuthorizationPosture::StandaloneLocalOwner,
        };
        let connection = RequestedTerminalSurfaceAccess::Hidden
            .connect_runtime_state(
                advertised,
                |options| {
                    assert!(!advertised.is_empty(), "must skip the probe on an old Host");
                    send(&mut host, 1, FrameBody::HelloAck(ack));
                    LocalConnection::attach_over_transport(transport, fence, "test".into(), options)
                },
                |error| Some(error),
            )
            .unwrap();
        if !advertised.is_empty() {
            let codec = FrameCodec::new(FrameLimits::default());
            let request = requests.read_frame(&codec).unwrap().unwrap();
            let FrameBody::Hello(hello) = &request.frame().body else {
                panic!("missing Hello")
            };
            assert!(hello.requests_runtime_state_only() && hello.valid_runtime_state_request());
            let requested = &hello.requested_capabilities;
            assert!(requested.iter().all(|c| Hello::runtime_state_capability(c)));
            for capability in ["agent_identity_projection_v1", "working_directory_frame_v1"] {
                assert!(requested.iter().any(|c| c == capability));
            }
        }
        (connection, host)
    }

    #[test]
    fn hidden_uses_the_same_paced_viewport_for_an_old_host_or_gateway() {
        let capable = [AGENT_RUNTIME_STATE_ONLY_CAPABILITY.to_owned()];
        for advertised in [&[][..], &capable[..]] {
            let (connection, _) = connect_hidden(advertised, &[AGENT_RUNTIME_STATE_CAPABILITY]);
            assert!(connection.is_none());
            let access = RequestedTerminalSurfaceAccess::Hidden;
            assert_eq!(access.surface_access(), TerminalSurfaceAccess::ReadOnly);
            let StructuredTerminalDelivery::Viewport(pace) = access.delivery("fallback") else {
                panic!("expected a hidden viewport");
            };
            assert_eq!(pace.due_at(ms(1000)), ms(2000));
        }
    }

    #[test]
    fn hidden_receives_state_identity_and_exit_without_a_terminal_seed_or_viewport() {
        use hmux_session_protocol::{
            Exit, ProviderConversationIdentityProjection, ProviderConversationIdentitySource,
        };
        let capabilities = [
            AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
            AGENT_RUNTIME_STATE_CAPABILITY,
            PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
        ];
        let (connection, mut host) =
            connect_hidden(&capabilities.map(str::to_owned), &capabilities);
        let connection = connection.expect("state-only connection");
        let fence = connection.hello_ack().actual_fence.clone();
        assert!(connection.initial_terminal_state().is_none());
        assert!(connection.initial_snapshot().is_none());
        let mut stream = AttachedStream::RuntimeState(Box::new(connection));
        assert_eq!(stream.position(), ("epoch".into(), 1, 0));
        let delivery = stream.delivery(RequestedTerminalSurfaceAccess::Hidden, "hidden");
        assert!(matches!(delivery, StructuredTerminalDelivery::Control));
        let records = [
            FrameBody::AgentRuntimeState(
                serde_json::from_value(serde_json::json!({
                    "terminal_epoch": "epoch", "revision": "1", "observed_through_output_seq": "50",
                    "lifecycle": "running", "activity": "working", "attention": "none",
                    "source": "provider_event"
                }))
                .unwrap(),
            ),
            FrameBody::ProviderConversationIdentity(ProviderConversationIdentityProjection {
                fence,
                revision: 1,
                observed_through_output_seq: 51,
                provider_id: "codex".into(),
                conversation_id: "conversation".into(),
                source: ProviderConversationIdentitySource::ProviderEvent,
            }),
            FrameBody::Exit(Exit {
                final_output_seq: 100,
                exit_code: Some(3),
                platform_status: None,
                reason: "done".into(),
            }),
        ];
        for (id, record) in (2..).zip(records) {
            send(&mut host, id, record.clone());
            let ConnectionRecord::Control(body) = delivery.read(&mut stream).unwrap() else {
                panic!("a hidden observer received a terminal frame");
            };
            assert_eq!(*body, record);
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
