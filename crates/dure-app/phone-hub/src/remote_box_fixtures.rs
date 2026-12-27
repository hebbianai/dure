//! The two remote boxes of the tests: their rows, and the sessions a phone
//! lists with them. What travels through a gateway is in `remote_box_tests`.

use super::*;
use crate::layout::{LayoutState, SidebarLayout};
use crate::server::LocalSessions;
use crate::test_hub::BOX_ID;

pub(crate) const REMOTE_BOX: &str = "gate";
pub(crate) const SILENT_BOX: &str = "away";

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
