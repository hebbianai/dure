//! A remote box through the whole hub: its rows in a phone's list, and an
//! `Attach` that copies frames between a paired phone and the gateway the
//! hub's host opened. The gateway is one end of a socket pair; the test holds
//! the other, as the box would. The screen link's tests reach the same boxes
//! through a screen.

use super::*;
use crate::catalog::HubBox;
use crate::layout::{LayoutState, SidebarLayout};
use crate::server::{CatalogSource, HubServices, LocalSessions};
use crate::terminal_width::TerminalWidths;
use crate::test_hub::{BOX_ID, PhoneStream, TestHub};
use dure_hub_protocol::hello::HubRequest;
use hmux_client::transport::TransportError;
use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

pub(crate) const REMOTE_BOX: &str = "gate";
pub(crate) const SILENT_BOX: &str = "away";
const PATIENCE: Duration = Duration::from_secs(10);

/// Longer than a frame takes to cross, shorter than [`PATIENCE`].
const QUIET: Duration = Duration::from_millis(300);

/// A host that reaches [`REMOTE_BOX`], whose gateway is the socket it was
/// given, and not [`SILENT_BOX`].
struct OneRemoteBox {
    gateway: Mutex<Option<UnixStream>>,
}

impl RemoteBoxes for OneRemoteBox {
    fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
        rows_of(&host.id).map(|rows| ListedBox {
            rows,
            account: Some(remote_account()),
        })
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        assert!(writable, "the phone asked for a writable attach");
        let stream = (host.id == REMOTE_BOX)
            .then(|| self.gateway.lock().unwrap().take())
            .flatten()
            .ok_or_else(|| "no route to the box".to_string())?;
        Ok(RemoteGateway::over(stream, ()).unwrap())
    }
}

/// A host that lists [`REMOTE_BOX`]'s rows and nothing more: it opens no
/// gateway and takes no paste.
pub(crate) struct RowsOnly;

impl RemoteBoxes for RowsOnly {
    fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
        rows_of(&host.id).map(ListedBox::from)
    }

    fn gateway(
        &self,
        _: &RemoteHost,
        _: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        Err("no gateway here".to_string().into())
    }
}

/// This box, with no session of its own.
pub(crate) struct NoSessions;

impl LocalBox for NoSessions {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        unreachable!("no test opens a session of this box")
    }

    fn census(&self, _budget: Duration) -> Result<Vec<SessionDescriptor>, String> {
        Ok(Vec::new())
    }

    fn process_started_unix_ms(&self, _process_id: u32) -> Option<u64> {
        None
    }
}

/// The account [`OneRemoteBox`] reads [`REMOTE_BOX`]'s rows as.
pub(crate) fn remote_account() -> HostMachine {
    HostMachine {
        user: "dev".to_string(),
        host_key_fingerprints: vec![dure_hub_protocol::fingerprint::of_der(b"gate's host key")],
    }
}

/// What [`REMOTE_BOX`] lists. No other box is reached.
pub(crate) fn rows_of(host_id: &str) -> Result<Vec<HubCatalogEntry>, String> {
    if host_id != REMOTE_BOX {
        return Err("no route to the box".to_string());
    }
    Ok(vec![row("seated"), row("unseated")])
}

fn row(session_id: &str) -> HubCatalogEntry {
    serde_json::from_value(serde_json::json!({
        "session_id": session_id,
        "session_name": null,
        "workspace_id": "workspace",
        "session_class": "standalone",
        "lifecycle": "ready",
        "provider_id": "shell",
        "runner_principal": "user",
        "runner_instance": "runner",
        "channel_epoch": "1",
        "host_instance_id": "host",
        "terminal_epoch": "terminal",
        "capabilities": [],
        "box_id": REMOTE_BOX,
        "box_label": "Gate",
    }))
    .unwrap()
}

fn remote_host(id: &str, name: &str) -> RemoteHost {
    RemoteHost {
        id: id.into(),
        name: name.into(),
        ssh: None,
    }
}

/// The sessions a phone lists when `remotes` reaches the two remote boxes.
pub(crate) fn sessions_reaching(remotes: Arc<dyn RemoteBoxes>) -> LocalSessions {
    let seat = serde_json::json!({
        "desktop": "Workspace", "project": "dure", "title": "Seated", "order": 0,
    });
    let layout = Arc::new(LayoutState::default());
    layout.set(SidebarLayout {
        placements: [("seated".to_string(), serde_json::from_value(seat).unwrap())].into(),
        desktop_order: vec!["Workspace".into()],
        remote_hosts: vec![
            remote_host(REMOTE_BOX, "Gate"),
            remote_host(SILENT_BOX, "Away"),
        ],
        ..Default::default()
    });
    LocalSessions {
        box_id: BOX_ID.into(),
        box_label: "Laptop".into(),
        chats: Arc::clone(&layout) as Arc<dyn ChatAgents>,
        layout,
        local: Arc::new(NoSessions),
        remotes,
        unplaced: Arc::new(NoUnplacedAgents),
        rows: None,
        live_states: false,
        recovery: Arc::new(crate::host::NoAgentRecovery),
        reads: None,
        questions: Default::default(),
    }
}

/// The same with a host that reaches [`REMOTE_BOX`] itself, and the far end of
/// that box's gateway.
fn two_remote_boxes() -> (LocalSessions, UnixStream) {
    let (hub_end, box_end) = UnixStream::pair().unwrap();
    box_end.set_read_timeout(Some(PATIENCE)).unwrap();
    let remotes = OneRemoteBox {
        gateway: Mutex::new(Some(hub_end)),
    };
    (sessions_reaching(Arc::new(remotes)), box_end)
}

/// A phone attached to [`REMOTE_BOX`], and that box's end of the gateway.
fn attached() -> (TestHub, PhoneStream, UnixStream) {
    let (sessions, box_end) = two_remote_boxes();
    let (hub, phone) = attach(sessions, Arc::default());
    (hub, phone, box_end)
}

/// A phone attached to [`REMOTE_BOX`] of the hub that serves `sessions`.
pub(crate) fn attach(
    sessions: LocalSessions,
    widths: Arc<TerminalWidths>,
) -> (TestHub, PhoneStream) {
    let hub = TestHub::start(|services| {
        HubServices {
            source: Arc::new(sessions),
            ..services
        }
        .observing_terminal_widths(widths)
    });
    let phone = hub.ask(HubRequest::Attach {
        attach_outcome: false,
        writable: true,
        box_id: REMOTE_BOX.into(),
    });
    (hub, phone)
}

pub(crate) fn frame(payload: &[u8]) -> Vec<u8> {
    let mut framed = (payload.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(payload);
    framed
}

pub(crate) fn read_exactly(stream: &mut impl Read, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).unwrap();
    bytes
}

/// The layout seats a remote box's rows like this box's own, and a box that
/// could not be read is named with its reason.
#[test]
fn a_remote_box_lists_its_rows_where_the_layout_seats_them() {
    let (sessions, _box_end) = two_remote_boxes();
    let catalog = sessions.catalog();

    let rows = catalog
        .sessions
        .iter()
        .map(|row| {
            (
                row.session_id.as_str(),
                row.box_id.as_str(),
                row.display_title.as_deref(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            ("seated", REMOTE_BOX, Some("Seated")),
            ("unseated", REMOTE_BOX, None),
        ]
    );
    assert_eq!(catalog.unreachable.len(), 1);
    assert_eq!(catalog.unreachable[0].box_id, SILENT_BOX);
    assert_eq!(catalog.unreachable[0].detail, "no route to the box");
    // The box it read names the account it read it as; the one it could not
    // read names none (#2247).
    assert_eq!(
        catalog.boxes,
        [HubBox::checked(REMOTE_BOX.into(), remote_account()).unwrap()]
    );
}

/// The rows just read say whose they are. Any other server goes by what its
/// backend proved to the app: one that runs chat agents alone, or none, and
/// one whose rows couldn't be read now.
#[test]
fn a_server_without_rows_is_named_by_the_account_the_app_proved() {
    let named = |box_id: &str, account| HubBox::checked(box_id.into(), account).unwrap();
    let proved = || HostMachine {
        user: "proved".into(),
        ..remote_account()
    };
    let (sessions, _box_end) = two_remote_boxes();
    let mut layout = sessions.layout.get();
    layout.box_accounts = [REMOTE_BOX, SILENT_BOX, "chats-alone"]
        .map(|box_id| named(box_id, proved()))
        .into();
    sessions.layout.set(layout);
    assert_eq!(
        sessions.catalog().boxes,
        [
            named(REMOTE_BOX, remote_account()),
            named(SILENT_BOX, proved()),
            named("chats-alone", proved()),
        ]
    );
}

#[test]
fn a_remote_attach_copies_frames_both_ways_until_the_box_ends_it() {
    let (_hub, mut phone, mut box_end) = attached();
    for round in 0..3_u8 {
        let upstream = frame(&[round; 40]);
        phone.write_all(&upstream).unwrap();
        phone.flush().unwrap();
        assert_eq!(read_exactly(&mut box_end, upstream.len()), upstream);

        let downstream = frame(&[round; 700]);
        box_end.write_all(&downstream).unwrap();
        assert_eq!(read_exactly(&mut phone, downstream.len()), downstream);
    }

    drop(box_end);
    assert_ended(&mut phone);
}

/// Nothing more comes on `stream`, and its reader is told so rather than left
/// waiting.
#[track_caller]
pub(crate) fn assert_ended(stream: &mut impl Read) {
    let ended = stream.read(&mut [0_u8; 1]);
    assert!(
        !matches!(&ended, Err(error) if matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        )),
        "the stream is still open: {ended:?}"
    );
    assert!(!matches!(ended, Ok(1..)), "a byte nobody sent");
}

/// A phone app that is killed detaches from nothing: its connection closes.
/// The attach ends all the same, with no output from the box needed to notice,
/// so no gateway stays running there for nobody.
#[test]
fn a_remote_attach_ends_when_the_phones_connection_closes_on_a_quiet_box() {
    let (_hub, phone, mut box_end) = attached();
    // The attach is up, and nothing is moving in either direction.
    box_end.set_read_timeout(Some(QUIET)).unwrap();
    assert!(box_end.read(&mut [0_u8; 1]).is_err());

    phone.sock.shutdown(Shutdown::Both).unwrap();

    box_end.set_read_timeout(Some(PATIENCE)).unwrap();
    assert_eq!(
        box_end.read(&mut [0_u8; 1]).expect("the gateway is told"),
        0
    );
}

/// Two phones on one hub, each with a terminal open on [`REMOTE_BOX`]. Removing one
/// ends its terminal on the box at once, though the box is quiet and that phone
/// still has its end open. The other phone's goes on.
#[test]
fn a_removed_phones_terminal_ends_at_once_and_no_other() {
    struct EachOnce(Mutex<Vec<UnixStream>>);
    impl RemoteBoxes for EachOnce {
        fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
            rows_of(&host.id).map(ListedBox::from)
        }

        fn gateway(
            &self,
            _: &RemoteHost,
            _: bool,
            _: &crate::permission::PhonePermission,
        ) -> Result<RemoteGateway, crate::host::GatewayError> {
            let stream = self
                .0
                .lock()
                .unwrap()
                .pop()
                .ok_or_else(|| "no more".to_string())?;
            Ok(RemoteGateway::over(stream, ()).unwrap())
        }
    }
    let (first, mut of_first) = UnixStream::pair().unwrap();
    let (second, mut of_second) = UnixStream::pair().unwrap();
    for end in [&of_first, &of_second] {
        end.set_read_timeout(Some(PATIENCE)).unwrap();
    }
    let boxes = EachOnce(Mutex::new(vec![second, first]));
    let (hub, mut removed) = attach(sessions_reaching(Arc::new(boxes)), Arc::default());
    let typed = frame(b"before");
    removed.write_all(&typed).unwrap();
    assert_eq!(read_exactly(&mut of_first, typed.len()), typed);
    let other = hub.registry().register("another phone".into()).unwrap();
    let attach = HubRequest::Attach {
        attach_outcome: false,
        writable: true,
        box_id: REMOTE_BOX.into(),
    };
    let mut stays = hub.ask_as(&other.token, attach);
    stays.write_all(&typed).unwrap();
    assert_eq!(read_exactly(&mut of_second, typed.len()), typed);

    hub.remove_phone_now();
    assert_eq!(of_first.read(&mut [0_u8; 1]).expect("it is told"), 0);
    let _ = removed.write_all(&frame(b"after"));
    assert_ended(&mut removed);
    let more = frame(b"the other goes on");
    stays.write_all(&more).unwrap();
    assert_eq!(read_exactly(&mut of_second, more.len()), more);
}

/// A phone removed while its terminal is being opened: whoever opens it hears that
/// nobody may have it any more, and what still came of it ends at once.
#[test]
fn a_terminal_that_opens_after_its_phone_was_removed_is_closed() {
    struct Slow {
        opened: Mutex<Option<UnixStream>>,
        began: std::sync::mpsc::Sender<()>,
        goes_on: Mutex<std::sync::mpsc::Receiver<()>>,
        wanted: std::sync::mpsc::Sender<bool>,
    }
    impl RemoteBoxes for Slow {
        fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
            rows_of(&host.id).map(ListedBox::from)
        }

        fn gateway(
            &self,
            _: &RemoteHost,
            _: bool,
            asked: &crate::permission::PhonePermission,
        ) -> Result<RemoteGateway, crate::host::GatewayError> {
            assert!(asked.holds());
            self.began.send(()).unwrap();
            self.goes_on.lock().unwrap().recv().unwrap();
            self.wanted.send(asked.holds()).unwrap();
            let stream = self.opened.lock().unwrap().take().unwrap();
            Ok(RemoteGateway::over(stream, ()).unwrap())
        }
    }
    let (hub_end, mut box_end) = UnixStream::pair().unwrap();
    box_end.set_read_timeout(Some(PATIENCE)).unwrap();
    let (began, has_begun) = std::sync::mpsc::channel();
    let (go_on, goes_on) = std::sync::mpsc::channel();
    let (wanted, was_wanted) = std::sync::mpsc::channel();
    let slow = Slow {
        opened: Mutex::new(Some(hub_end)),
        began,
        goes_on: Mutex::new(goes_on),
        wanted,
    };
    let (hub, _phone) = attach(sessions_reaching(Arc::new(slow)), Arc::default());
    has_begun.recv_timeout(PATIENCE).unwrap();
    hub.remove_phone_now();
    go_on.send(()).unwrap();
    assert!(!was_wanted.recv_timeout(PATIENCE).unwrap());
    assert_eq!(box_end.read(&mut [0_u8; 1]).expect("it is closed"), 0);
}

/// A gateway over a link that died: it takes what is typed, ends with nothing but its
/// interrupt, and says when that comes.
struct DeadLink {
    typed: std::sync::mpsc::Sender<Vec<u8>>,
    ended: std::sync::mpsc::Sender<()>,
}

impl DeadLink {
    fn gateway(self) -> RemoteGateway {
        struct Waits(std::sync::mpsc::Receiver<()>);
        impl Read for Waits {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Ok(0)
            }
        }
        struct Takes(std::sync::mpsc::Sender<Vec<u8>>);
        impl FrameWriter for Takes {
            fn write_frame(&mut self, encoded: &[u8]) -> Result<(), TransportError> {
                let _ = self.0.send(encoded.to_vec());
                Ok(())
            }

            fn close_write(&mut self) -> Result<(), TransportError> {
                Ok(())
            }
        }
        struct Ends(
            Mutex<Option<std::sync::mpsc::Sender<()>>>,
            std::sync::mpsc::Sender<()>,
        );
        impl TransportInterrupt for Ends {
            fn interrupt(&self) {
                if self.0.lock().unwrap().take().is_some() {
                    let _ = self.1.send(());
                }
            }
        }
        let (ends, waits) = std::sync::mpsc::channel();
        RemoteGateway {
            reader: Box::new(Waits(waits)),
            writer: Box::new(Takes(self.typed)),
            interrupt: Arc::new(Ends(Mutex::new(Some(ends)), self.ended)),
        }
    }
}

struct Opens(Mutex<Option<DeadLink>>);

impl RemoteBoxes for Opens {
    fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
        rows_of(&host.id).map(ListedBox::from)
    }

    fn gateway(
        &self,
        _: &RemoteHost,
        _: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        let link = self
            .0
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| "no more".to_string())?;
        Ok(link.gateway())
    }
}

/// A removed phone's terminal on a server ends at once, also where the server says
/// nothing more: the hub ends it and waits for neither side.
#[test]
fn a_removed_phones_terminal_is_ended_by_the_hub() {
    let (typed, was_typed) = std::sync::mpsc::channel();
    let (ended, has_ended) = std::sync::mpsc::channel();
    let boxes = Opens(Mutex::new(Some(DeadLink { typed, ended })));
    let (hub, mut phone) = attach(sessions_reaching(Arc::new(boxes)), Arc::default());
    let before = frame(b"before");
    phone.write_all(&before).unwrap();
    assert_eq!(was_typed.recv_timeout(PATIENCE).unwrap(), before);
    assert!(has_ended.try_recv().is_err());

    hub.remove_phone_now();
    has_ended.recv_timeout(PATIENCE).expect("the hub ends it");
}

/// What still arrives from a phone that was removed is passed on to no server,
/// whatever becomes of its socket.
#[test]
fn a_server_gets_nothing_more_from_a_removed_phone() {
    let (typed, was_typed) = std::sync::mpsc::channel();
    let (ended, _has_ended) = std::sync::mpsc::channel();
    let boxes = Opens(Mutex::new(Some(DeadLink { typed, ended })));
    let (hub, mut phone) = attach(sessions_reaching(Arc::new(boxes)), Arc::default());
    let before = frame(b"before");
    phone.write_all(&before).unwrap();
    assert_eq!(was_typed.recv_timeout(PATIENCE).unwrap(), before);

    hub.connections().let_go_of_all();
    phone.write_all(&frame(b"after")).unwrap();
    phone.flush().unwrap();
    // The input ended, rather than that nothing came for a while.
    let more = was_typed.recv_timeout(PATIENCE);
    assert_eq!(more, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    // Ends the gateway too, which waits for nothing else.
    hub.remove_phone_now();
    phone.sock.shutdown(Shutdown::Both).unwrap();
}

/// The same for a terminal on this computer, whose gateway is a program here.
#[test]
fn a_session_here_gets_nothing_more_from_a_removed_phone() {
    let folder = tempfile::tempdir().unwrap();
    let (program, typed) = (folder.path().join("gateway"), folder.path().join("typed"));
    // It keeps its own output open for as long as it reads.
    program_of(&program, &format!("cat > '{}'", typed.display()));
    let hub = TestHub::start(|services| HubServices {
        gateway: Some(crate::server::GatewayProcess::new(
            BOX_ID.into(),
            program,
            folder.path().into(),
        )),
        ..services
    });
    let mut phone = hub.ask(HubRequest::Attach {
        attach_outcome: false,
        writable: true,
        box_id: BOX_ID.into(),
    });
    let before = frame(b"before");
    phone.write_all(&before).unwrap();
    phone.flush().unwrap();
    let until = std::time::Instant::now() + PATIENCE;
    while std::fs::read(&typed).unwrap_or_default() != before {
        assert!(std::time::Instant::now() < until, "nothing was typed");
        std::thread::sleep(Duration::from_millis(10));
    }

    hub.connections().let_go_of_all();
    phone.write_all(&frame(b"after")).unwrap();
    phone.flush().unwrap();
    assert_ended(&mut phone);
    assert_eq!(std::fs::read(&typed).unwrap(), before);
}

/// A program that runs `script`.
fn program_of(path: &std::path::Path, script: &str) {
    crate::fixture_executable::write_fixture_executable(path, format!("#!/bin/sh\n{script}\n"));
}

/// A removed phone's terminal on this computer ends at once too, also where its gateway
/// pays its input no mind.
#[test]
fn a_removed_phones_terminal_here_is_ended_by_the_hub() {
    let folder = tempfile::tempdir().unwrap();
    let (program, began) = (folder.path().join("gateway"), folder.path().join("began"));
    // The hub asks it what it knows before it starts it (`attach.rs`): nothing.
    program_of(
        &program,
        &format!(
            "[ \"$1\" = capabilities ] && exit 0; touch '{}'; exec sleep 30",
            began.display()
        ),
    );
    let hub = TestHub::start(|services| HubServices {
        gateway: Some(crate::server::GatewayProcess::new(
            BOX_ID.into(),
            program,
            folder.path().into(),
        )),
        ..services
    });
    let _phone = hub.ask(HubRequest::Attach {
        attach_outcome: false,
        writable: true,
        box_id: BOX_ID.into(),
    });
    let wait = |what: &str, so: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + PATIENCE;
        while !so() {
            assert!(std::time::Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait("it never began", &|| began.exists());
    hub.remove_phone_now();
    wait("it goes on", &|| hub.connections().len() == 0);
}

// Send the actual new greeting through the relay, independently of the hub's decoder.
pub(crate) fn ask_outcome(hub: &TestHub, box_id: &str) -> PhoneStream {
    use dure_hub_protocol::{frame as wire, hello};
    let greeting = wire::encode(
        &serde_json::json!({
            "hub_hello_version": hello::HUB_HELLO_VERSION, "token": hub.token(),
            "request": {"kind":"attach", "writable":true, "box_id":box_id, "attach_outcome":true}
        }),
        wire::MAX_HELLO_BYTES,
    )
    .unwrap();
    let mut phone = hub.send(&greeting);
    let ack: serde_json::Value = wire::read(&mut phone, wire::MAX_HELLO_BYTES).unwrap();
    assert_eq!(ack["attach_outcome"], true);
    phone
}

pub(crate) fn failed(mut phone: PhoneStream, code: &str) {
    let expected = frame(format!(r#"{{"kind":"failed","code":"{code}"}}"#).as_bytes());
    assert_eq!(read_exactly(&mut phone, expected.len()), expected);
    assert_ended(&mut phone);
}

#[test]
fn attach_outcome_precedes_the_exact_terminal_bytes_only_when_requested() {
    let (sessions, mut far) = two_remote_boxes();
    let hub = TestHub::start(|services| HubServices {
        source: Arc::new(sessions),
        ..services
    });
    let mut phone = ask_outcome(&hub, REMOTE_BOX);
    let opened = frame(br#"{"kind":"opened"}"#);
    assert_eq!(read_exactly(&mut phone, opened.len()), opened);
    let data = frame(br#"{"kind":"failed","code":"verify"}"#);
    far.write_all(&data).unwrap();
    assert_eq!(read_exactly(&mut phone, data.len()), data);
    drop(far);
    assert_ended(&mut phone);
    assert_ended(&mut ask_outcome(&hub, "unknown"));
}

#[test]
fn attach_outcome_is_silent_after_the_phone_loses_permission() {
    let (began, started) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let hub = TestHub::start(|mut services| {
        services.gateway = services.gateway.map(|gateway| {
            gateway.verified_by(Arc::new(move || {
                began.send(()).unwrap();
                wait.lock().unwrap().recv_timeout(PATIENCE).unwrap();
                Err("private path".into())
            }))
        });
        services
    });
    let mut phone = ask_outcome(&hub, BOX_ID);
    started.recv_timeout(PATIENCE).unwrap();
    hub.connections().let_go_of_all();
    resume.send(()).unwrap();
    assert_ended(&mut phone);
    hub.connections().permit_nothing(true);
    assert_ended(&mut ask_outcome(&hub, BOX_ID));
    hub.remove_phone_now();
    let request = HubRequest::Attach {
        writable: true,
        box_id: BOX_ID.into(),
        attach_outcome: true,
    };
    let hello = dure_hub_protocol::hello::encode_phone_hello_for(hub.token(), request).unwrap();
    assert_ended(&mut hub.send(&hello));
}

#[test]
fn attach_outcome_for_wrong_program_is_absent_for_an_older_phone() {
    let hub = TestHub::start(|mut services| {
        services.gateway = services
            .gateway
            .map(|gateway| gateway.verified_by(Arc::new(|| Err("private path".into()))));
        services
    });
    use dure_hub_protocol::hello;
    let greeting = hello::encode_hello_for(
        hub.token(),
        HubRequest::Attach {
            attach_outcome: false,
            writable: true,
            box_id: BOX_ID.into(),
        },
    )
    .unwrap();
    let mut phone = hub.send(&greeting);
    let ack = hello::encode_ack(hub.phone_id(), "test phone").unwrap();
    assert_eq!(read_exactly(&mut phone, ack.len()), ack);
    assert_ended(&mut phone);
    failed(ask_outcome(&hub, BOX_ID), "verify");
}

fn local_failure(script: Option<&str>, code: &str) {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("gateway");
    if let Some(script) = script {
        program_of(&program, script);
    }
    let hub = TestHub::start(|services| HubServices {
        gateway: Some(crate::server::GatewayProcess::new(
            BOX_ID.into(),
            program,
            folder.path().into(),
        )),
        ..services
    });
    failed(ask_outcome(&hub, BOX_ID), code);
}

#[test]
fn attach_outcome_for_a_missing_program() {
    local_failure(None, "capabilities");
}

#[test]
fn attach_outcome_for_a_silent_program() {
    local_failure(Some("exec sleep 30"), "capabilities");
}

#[test]
fn attach_outcome_when_the_gateway_cannot_start_after_the_probe() {
    local_failure(Some(r#"chmod -x "$0""#), "start");
}

#[test]
fn attach_outcome_carries_only_the_closed_server_reasons() {
    use crate::own_boxes::Unreached::*;
    struct CannotReach(crate::own_boxes::Unreached);
    impl RemoteBoxes for CannotReach {
        fn catalog(&self, _: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
            unreachable!()
        }
        fn gateway(
            &self,
            _: &RemoteHost,
            _: bool,
            _: &crate::permission::PhonePermission,
        ) -> Result<RemoteGateway, crate::host::GatewayError> {
            Err(self.0.into())
        }
    }
    for (why, code) in [
        (Unreachable, "unreachable"),
        (LoginRefused, "login_refused"),
        (OtherHostKey, "other_host_key"),
        (NotTold, "not_told"),
        (Password, "password"),
        (RsaHostKey, "rsa_host_key"),
        (RsaLogin, "rsa_login"),
        (NoKeyFile, "no_key_file"),
        (KeyLocked, "key_locked"),
        (KeyUnusable, "key_unusable"),
        (Untrusted, "untrusted"),
        (Revoked, "revoked"),
        (Route, "route"),
        (Failed("private details"), "other_host"),
    ] {
        let sessions = sessions_reaching(Arc::new(CannotReach(why)));
        let hub = TestHub::start(|services| HubServices {
            source: Arc::new(sessions),
            ..services
        });
        failed(ask_outcome(&hub, REMOTE_BOX), code);
    }
}
