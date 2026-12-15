//! What the hub's own watch read, as this box's catalog serves it.

use super::*;
use crate::alerts::AlertRules;
use crate::host::remote_box_tests::{REMOTE_BOX, rows_of, sessions_reaching};
use crate::host::{LocalBox, RemoteBoxes, RemoteGateway};
use crate::layout::{RemoteHost, SidebarLayout};
use crate::screen_link::hub::Published;
use crate::server::{CatalogSource as _, LocalSessions};
use crate::test_hub::BOX_ID;
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_session_protocol::AgentApprovalChoice;
use serde_json::{Value, json};
use std::time::Duration;

/// A host no screen publishes anything to.
struct NoScreen;

impl Published for NoScreen {
    fn layout(&self, _: SidebarLayout) {}

    fn launch_offer(&self, _: HubLaunchOffer) {}

    fn alert_rules(&self, _: AlertRules) {}

    fn ssh_key_asks(&self, _: Vec<dure_hub_protocol::ssh_key_ask::HubSshKeyAsk>) {}

    fn screen_left(&self) {}
}

/// This box, with these sessions.
struct ThisBox(Vec<SessionDescriptor>);

impl LocalBox for ThisBox {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        unreachable!("the list opens no session")
    }

    fn census(&self, _: Duration) -> Result<Vec<SessionDescriptor>, String> {
        Ok(self.0.clone())
    }

    fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
        None
    }
}

/// The remote box `rows_of` lists, with sessions of the same ids as this
/// box's.
struct TheRemoteBox;

impl RemoteBoxes for TheRemoteBox {
    fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<Vec<HubCatalogEntry>, String> {
        rows_of(&host.id)
    }

    fn gateway(&self, _: &RemoteHost, _: bool) -> Result<RemoteGateway, String> {
        unreachable!("no phone attaches")
    }
}

/// What the watch read, while no screen is attached.
fn unattached() -> Arc<WatchedApprovals> {
    let link = HubLink::new("g-1".into(), Arc::new(NoScreen), Arc::default());
    Arc::new(WatchedApprovals::new(link))
}

/// One of this box's sessions, in the Host generation `rows_of` names too.
fn session(session_id: &str) -> SessionDescriptor {
    let mut session = crate::test_hub::descriptor();
    session.session_id = session_id.into();
    session.workspace_id = "workspace".into();
    session.terminal_epoch = "terminal".into();
    session
}

/// An approval as a reading of that generation showed it.
fn asking(attention_id: &str) -> WatchedApproval {
    WatchedApproval {
        workspace_id: "workspace".into(),
        terminal_epoch: "terminal".into(),
        approval: SessionApproval {
            attention_id: attention_id.into(),
            request: SessionApprovalRequest {
                tool_name: "Bash".into(),
                summary: Some("ls -la".into()),
                choices: vec!["approve".into(), "deny".into()],
                dialog_name: Some("approve Bash: ls -la".into()),
                whole: true,
            },
        },
    }
}

/// This box's `sessions` and the remote box's, as a phone lists them.
fn listed(
    watched: Option<Arc<WatchedApprovals>>,
    layout: Option<SidebarLayout>,
    sessions: Vec<SessionDescriptor>,
) -> HubCatalog {
    let LocalSessions {
        box_id,
        box_label,
        layout: state,
        chats,
        remotes,
        unplaced,
        ..
    } = sessions_reaching(Arc::new(TheRemoteBox));
    if let Some(layout) = layout {
        state.set(layout);
    }
    LocalSessions {
        box_id,
        box_label,
        layout: state,
        chats,
        local: Arc::new(ThisBox(sessions)),
        remotes,
        unplaced,
        watched,
        rows: None,
    }
    .catalog()
}

/// Each listed row's presentation that holds an approval, as the phone reads
/// it, by box and session.
fn served(catalog: &HubCatalog) -> Vec<(String, String, Value)> {
    let catalog = serde_json::to_value(catalog).unwrap();
    catalog["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| !row["presentation"]["approval"].is_null())
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap().to_owned();
            (
                field("box_id"),
                field("session_id"),
                row["presentation"].clone(),
            )
        })
        .collect()
}

/// The approval the watch read reaches the row of that session on this box,
/// read in that Host generation: not its neighbour, not the remote box's row
/// of the same id, and not a row of another workspace or terminal epoch.
#[test]
fn the_catalog_serves_what_the_watch_read_on_that_sessions_row_alone() {
    let watched = unattached();
    watched.read("seated", Some(asking("attention-1")));
    let before = WatchedApproval {
        terminal_epoch: "terminal-before".into(),
        ..asking("attention-2")
    };
    watched.read("unseated", Some(before));
    let elsewhere = WatchedApproval {
        workspace_id: "another-workspace".into(),
        ..asking("attention-3")
    };
    watched.read("other", Some(elsewhere));
    let sessions = ["seated", "unseated", "other", "neighbour"].map(session);

    let catalog = listed(Some(watched), None, sessions.into());
    assert_eq!(
        catalog
            .sessions
            .iter()
            .filter(|row| row.box_id == REMOTE_BOX)
            .count(),
        2
    );
    // The presentation the phone's `approval_detail` reads: the attention id
    // its alert names, and what that request asks.
    assert_eq!(
        served(&catalog),
        [(
            BOX_ID.to_owned(),
            "seated".to_owned(),
            json!({
                "approval": {
                    "attentionId": "attention-1",
                    "request": {
                        "toolName": "Bash",
                        "summary": "ls -la",
                        "choices": ["approve", "deny"],
                        "dialogName": "approve Bash: ls -la",
                        "whole": true,
                    },
                },
            }),
        )]
    );
}

/// A row that has an approval of its own keeps it.
#[test]
fn a_rows_own_approval_stands() {
    let seat = json!({
        "desktop": "Workspace", "project": "dure", "title": "Seated", "order": 0,
        "presentation": {
            "projectName": "dure",
            "approval": {
                "attentionId": "attention-screen",
                "request": { "toolName": "Read", "choices": ["approve", "deny"] },
            },
        },
    });
    let layout = SidebarLayout {
        placements: [("seated".to_string(), serde_json::from_value(seat).unwrap())].into(),
        desktop_order: vec!["Workspace".into()],
        ..Default::default()
    };
    let watched = unattached();
    watched.read("seated", Some(asking("attention-watch")));

    let catalog = listed(Some(watched), Some(layout), vec![session("seated")]);
    let rows = served(&catalog);
    let here: Vec<&Value> = rows
        .iter()
        .filter(|(box_id, ..)| box_id == BOX_ID)
        .map(|(.., presentation)| &presentation["approval"]["attentionId"])
        .collect();
    assert_eq!(here, [&json!("attention-screen")], "{rows:?}");
}

/// Without an approval read of its sessions, the catalog is as it is where
/// nothing watches: none was read, the last reading held none, or it is of
/// a session this box does not list.
#[test]
fn without_an_approval_read_the_catalog_is_as_where_nothing_watches() {
    let sessions = || vec![session("seated"), session("unseated")];
    let nothing_watches = listed(None, None, sessions());
    assert!(served(&nothing_watches).is_empty());

    let watched = unattached();
    assert_eq!(
        listed(Some(Arc::clone(&watched)), None, sessions()),
        nothing_watches
    );
    watched.read("seated", Some(asking("attention-1")));
    watched.read("seated", None);
    watched.read("elsewhere", Some(asking("attention-2")));
    assert_eq!(listed(Some(watched), None, sessions()), nothing_watches);
}

/// The watch holds the approvals of at most 512 agents, the newest read.
#[test]
fn the_newest_read_512_are_held() {
    let watched = unattached();
    for agent in 0..512 {
        watched.read(&format!("agent-{agent}"), Some(asking("attention-1")));
    }
    watched.read("agent-0", Some(asking("attention-2")));
    watched.read("agent-512", Some(asking("attention-1")));
    let mut rows = ["agent-0", "agent-1", "agent-2", "agent-512"]
        .map(|key| crate::catalog::entry_from(&session(key), BOX_ID, "Laptop"));
    watched.serve(&mut rows);
    let held: Vec<(&str, Option<&str>)> = rows
        .iter()
        .map(|row| {
            let approval = row
                .presentation
                .as_ref()
                .and_then(|it| it.approval.as_ref());
            (
                row.session_id.as_str(),
                approval.map(|it| it.attention_id.as_str()),
            )
        })
        .collect();
    assert_eq!(
        held,
        [
            ("agent-0", Some("attention-2")),
            ("agent-1", None),
            ("agent-2", Some("attention-1")),
            ("agent-512", Some("attention-1")),
        ]
    );
}

/// The approval is what the desktop publishes of the Host's request: the
/// characters that only format text are dropped, so no request reads as
/// another, and a summary with nothing left is none. Dropping any, it no longer
/// says the whole request.
#[test]
fn the_approval_is_what_the_desktop_publishes() {
    let asks = |tool_name: &str, summary: &str| AgentApprovalRequest {
        tool_name: tool_name.into(),
        summary: summary.into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        dialog: None,
        dialog_name: Some("approve Bash: x".into()),
        whole: true,
        always: None,
    };
    let request = |summary: &str| asks("Ba\u{200B}sh", summary);
    let shown = approval("attention-1", &request("rm -rf\u{202E}gpj.exe\n\tbuild"));
    assert_eq!(
        shown,
        SessionApproval {
            attention_id: "attention-1".into(),
            request: SessionApprovalRequest {
                tool_name: "Bash".into(),
                summary: Some("rm -rfgpj.exe\n\tbuild".into()),
                choices: vec!["approve".into(), "deny".into()],
                dialog_name: Some("approve Bash: x".into()),
                whole: false,
            },
        }
    );
    for (tool_name, summary, whole) in [
        ("Bash", "rm -rf build\n\tls", true),
        ("Bash", "", true),
        ("Bash", "rm -rf\u{202E}gpj.exe", false),
        ("Bash", "\u{FEFF}", false),
        ("Ba\u{200B}sh", "ls", false),
    ] {
        let shown = approval("attention-1", &asks(tool_name, summary));
        assert_eq!(shown.request.whole, whole, "{tool_name:?} {summary:?}");
    }
    let partial = AgentApprovalRequest {
        whole: false,
        ..asks("Write", "/tmp/a")
    };
    assert!(!approval("attention-1", &partial).request.whole);
    // Without its dialog on the terminal, no choice can be given.
    let elsewhere = AgentApprovalRequest {
        dialog_name: None,
        ..request("ls")
    };
    let shown = approval("attention-1", &elsewhere).request;
    assert_eq!((shown.choices, shown.dialog_name), (vec![], None));
    for nothing in ["", "\u{200B}\u{FEFF}"] {
        assert_eq!(
            approval("attention-1", &request(nothing)).request.summary,
            None
        );
    }
}
