//! A remote box through the whole hub: its rows in a phone's list, and an
//! `Attach` that copies frames between a paired phone and the gateway the
//! hub's host opened. The gateway is one end of a socket pair; the test holds
//! the other, as the box would.

use super::*;
use crate::layout::{LayoutState, SidebarLayout};
use crate::server::{CatalogSource, HubServices, LocalSessions};
use crate::test_hub::{BOX_ID, PhoneStream, TestHub};
use dure_hub_protocol::hello::HubRequest;
use hmux_client::transport::TransportError;
use std::io::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

const REMOTE_BOX: &str = "gate";
const SILENT_BOX: &str = "away";
const PATIENCE: Duration = Duration::from_secs(10);

/// Longer than a frame takes to cross, shorter than [`PATIENCE`].
const QUIET: Duration = Duration::from_millis(300);

struct SocketWriter(UnixStream);

impl FrameWriter for SocketWriter {
    fn write_frame(&mut self, encoded: &[u8]) -> Result<(), TransportError> {
        self.0
            .write_all(encoded)
            .map_err(|source| TransportError::Io {
                operation: "write to the test gateway",
                source,
            })
    }

    fn close_write(&mut self) -> Result<(), TransportError> {
        let _ = self.0.shutdown(Shutdown::Write);
        Ok(())
    }
}

struct SocketInterrupt(UnixStream);

impl TransportInterrupt for SocketInterrupt {
    fn interrupt(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// A host that reaches [`REMOTE_BOX`], whose gateway is the socket it was
/// given, and not [`SILENT_BOX`].
struct OneRemoteBox {
    gateway: Mutex<Option<UnixStream>>,
}

impl RemoteBoxes for OneRemoteBox {
    fn catalog(&self, host: &RemoteHost) -> Result<Vec<HubCatalogEntry>, String> {
        if host.id != REMOTE_BOX {
            return Err("no route to the box".to_string());
        }
        Ok(vec![row("seated", host), row("unseated", host)])
    }

    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<RemoteGateway, String> {
        assert!(writable, "the phone asked for a writable attach");
        let stream = (host.id == REMOTE_BOX)
            .then(|| self.gateway.lock().unwrap().take())
            .flatten()
            .ok_or("no route to the box")?;
        Ok(RemoteGateway {
            reader: Box::new(stream.try_clone().unwrap()),
            writer: Box::new(SocketWriter(stream.try_clone().unwrap())),
            interrupt: Arc::new(SocketInterrupt(stream)),
        })
    }
}

/// This box, with no session of its own.
struct NoSessions;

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

fn row(session_id: &str, host: &RemoteHost) -> HubCatalogEntry {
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
        "box_id": host.id,
        "box_label": host.name,
    }))
    .unwrap()
}

fn remote_host(id: &str, name: &str) -> RemoteHost {
    RemoteHost {
        id: id.into(),
        name: name.into(),
        host: "box.invalid".into(),
        port: 22,
        user: "dev".into(),
        auth: "agent".into(),
        secret_id: None,
        key_path: None,
    }
}

/// The sessions a phone lists, and the far end of [`REMOTE_BOX`]'s gateway.
fn two_remote_boxes() -> (LocalSessions, UnixStream) {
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
    let (hub_end, box_end) = UnixStream::pair().unwrap();
    box_end.set_read_timeout(Some(PATIENCE)).unwrap();
    let sessions = LocalSessions {
        box_id: BOX_ID.into(),
        box_label: "Laptop".into(),
        chats: Arc::clone(&layout) as Arc<dyn ChatAgents>,
        layout,
        local: Arc::new(NoSessions),
        remotes: Arc::new(OneRemoteBox {
            gateway: Mutex::new(Some(hub_end)),
        }),
        unplaced: Arc::new(NoUnplacedAgents),
    };
    (sessions, box_end)
}

/// A phone attached to [`REMOTE_BOX`], and that box's end of the gateway.
fn attached() -> (TestHub, PhoneStream, UnixStream) {
    let (sessions, box_end) = two_remote_boxes();
    let hub = TestHub::start(|services| HubServices {
        source: Arc::new(sessions),
        ..services
    });
    let phone = hub.ask(HubRequest::Attach {
        writable: true,
        box_id: REMOTE_BOX.into(),
    });
    (hub, phone, box_end)
}

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut framed = (payload.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(payload);
    framed
}

fn read_exactly(stream: &mut impl Read, length: usize) -> Vec<u8> {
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
    // Nothing more comes, and the phone is told so rather than left waiting.
    let ended = phone.read(&mut [0_u8; 1]);
    assert!(
        !matches!(&ended, Err(error) if matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        )),
        "the phone's stream outlived the box's: {ended:?}"
    );
    assert!(!matches!(ended, Ok(1..)), "a byte the box never sent");
}

/// A phone that loses its network says nothing. Its attach ends all the same,
/// with no output from the box needed to notice, so no gateway stays running
/// there for nobody.
#[test]
fn a_remote_attach_ends_when_the_phone_leaves_a_quiet_box() {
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
