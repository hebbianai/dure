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

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        assert!(writable, "the phone asked for a writable attach");
        let stream = (host.id == REMOTE_BOX)
            .then(|| self.gateway.lock().unwrap().take())
            .flatten()
            .ok_or("no route to the box")?;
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

    fn gateway(&self, _: &RemoteHost, _: bool) -> Result<RemoteGateway, String> {
        Err("no gateway here".to_string())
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
