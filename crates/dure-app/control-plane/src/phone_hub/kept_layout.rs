//! The sidebar layout this hub keeps for its phones (#1246).
//!
//! A phone remembers the last layout a computer sent and draws only the rows
//! it seats. The screen publishes the layout while the app is open. Once the
//! screen is gone nobody sends it again until the app opens, and a backend
//! that restarts meanwhile would have none to send. So this hub keeps what
//! holds without a screen (`SidebarLayout::kept`): in memory for its catalog,
//! and as a [`KeptFile`] in its home for the next host. The catalog then seats
//! the agents the screen never saw (`dure_phone_hub::seats`).
//!
//! The file is there for phones alone: with none that may come it is deleted
//! (#2485). What an attached screen published stays in memory then, so that a
//! phone paired later is sent it, and goes with the screen.

use super::kept_file::{Kept, KeptFile, Switch};
use crate::ControlPlaneError;
use crate::backend_log::event::OwnFile;
use dure_phone_hub::layout::{ChatAgent, LayoutState, RemoteHost, SessionPlacement, SidebarLayout};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The kept layout's file in the hub's home.
#[cfg(test)]
pub(crate) const FILE: &str = SidebarLayout::FILE;
const VERSION: u16 = 1;

/// The file: the kept seats, the group order, each remote box by its id and
/// name, and each chat agent by its ids. Unknown fields are ignored, so a
/// later field needs no new version.
#[derive(Deserialize, Serialize)]
struct LayoutFile {
    screen_layout_version: u16,
    placements: HashMap<String, SessionPlacement>,
    desktop_order: Vec<String>,
    #[serde(default)]
    remote_hosts: Vec<RemoteHost>,
    #[serde(default)]
    chat_agents: Vec<ChatAgent>,
}

impl Kept for SidebarLayout {
    const FILE: &'static str = "screen-layout.json";
    const LOGGED_AS: OwnFile = OwnFile::Sidebar;
    /// A kept layout reaches a phone in one catalog frame, so it is never
    /// larger.
    const MAX_FILE_BYTES: u64 = dure_hub_protocol::frame::MAX_CATALOG_BYTES as u64;
    /// A phone with last week's sidebar is better off than one with none.
    const OLDER_IS_GOOD: bool = true;

    fn nothing() -> Self {
        Self::default()
    }

    fn read(file: &[u8]) -> Result<(Self, bool), &'static str> {
        let file: LayoutFile = serde_json::from_slice(file).map_err(|_| "it is not readable")?;
        if file.screen_layout_version != VERSION {
            return Err("it has another version");
        }
        let layout = Self {
            placements: file.placements,
            desktop_order: file.desktop_order,
            remote_hosts: file.remote_hosts,
            chat_agents: file.chat_agents,
            // What the app proved holds while it runs, so no file says it.
            servers: Vec::new(),
            box_accounts: Vec::new(),
        };
        Ok((layout, true))
    }

    fn write(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(&LayoutFile {
            screen_layout_version: VERSION,
            placements: self.placements.clone(),
            desktop_order: self.desktop_order.clone(),
            remote_hosts: self.remote_hosts.clone(),
            chat_agents: self.chat_agents.clone(),
        })
    }
}

pub(crate) struct KeptLayout {
    seats: Arc<Seats>,
    file: KeptFile<SidebarLayout>,
}

/// The layout the catalog reads, and whose it is.
struct Seats {
    layout: Arc<LayoutState>,
    /// Let go of before the file is told anything: it tells what it read under
    /// a lock of its own.
    by: Mutex<By>,
}

struct By {
    /// The attached screen published it.
    screen: bool,
    /// Whether a phone may be sent it, as it was last said. While the home can't
    /// be read that is not known, and no seat is taken away.
    switch: Switch,
}

impl Seats {
    fn by(&self) -> MutexGuard<'_, By> {
        self.by.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl KeptLayout {
    /// For the hub's `home`. It reads nothing until it hears that a phone may
    /// come.
    pub(super) fn new(home: &Path) -> Self {
        let seats = Arc::new(Seats {
            layout: Arc::default(),
            by: Mutex::new(By {
                screen: false,
                switch: Switch::Unknown,
            }),
        });
        let heard = {
            let seats = Arc::clone(&seats);
            Box::new(move |kept: &SidebarLayout| {
                let by = seats.by();
                // What is in memory already is newer: a screen's, or what it
                // left while the home could not be read.
                let known = seats.layout.get().is_published();
                if by.switch == Switch::On && !by.screen && !known {
                    seats.layout.set(kept.clone());
                }
            })
        };
        Self {
            seats,
            file: KeptFile::new(home, heard),
        }
    }

    /// The layout the hub's catalog reads.
    pub(crate) fn layout(&self) -> Arc<LayoutState> {
        Arc::clone(&self.seats.layout)
    }

    /// It is `switch` now, as [`KeptFile::tend`] takes it.
    pub(super) fn tend(&self, switch: Switch) {
        let kept = self.turn(switch);
        self.file.tend(switch);
        self.tell(kept);
    }

    /// [`Self::tend`], once the disk followed too, or why it could not.
    pub(super) fn follow(&self, switch: Switch) -> Result<(), ControlPlaneError> {
        let kept = self.turn(switch);
        let followed = self.file.follow(switch);
        self.tell(kept);
        followed
    }

    /// What the file has to be told where it is on from now: what is in memory
    /// is newer than what it says.
    fn turn(&self, switch: Switch) -> Option<SidebarLayout> {
        let mut by = self.seats.by();
        let before = std::mem::replace(&mut by.switch, switch);
        if switch == Switch::Off && !by.screen {
            self.seats.layout.set(SidebarLayout::default());
        }
        let begins = switch == Switch::On && before != Switch::On;
        let layout = begins.then(|| self.seats.layout.get())?;
        layout.is_published().then(|| layout.kept())
    }

    fn tell(&self, kept: Option<SidebarLayout>) {
        if let Some(kept) = kept {
            self.file.tell(kept);
        }
    }

    /// The screen published `layout`. One with no group and no seat is the
    /// one an app starts with before its screen published anything, and
    /// never replaces what is kept.
    pub(crate) fn publish(&self, layout: SidebarLayout) {
        if !layout.is_published() {
            return;
        }
        let kept = layout.kept();
        {
            let mut by = self.seats.by();
            by.screen = true;
            self.seats.layout.publish(layout);
        }
        self.file.tell(kept);
    }

    /// The screen is gone: only what holds without it is kept, and nothing
    /// where no phone may be sent it.
    pub(crate) fn screen_left(&self) {
        let mut by = self.seats.by();
        by.screen = false;
        let left = match by.switch {
            Switch::On | Switch::Unknown => self.seats.layout.get().kept(),
            Switch::Off => SidebarLayout::default(),
        };
        self.seats.layout.set(left);
    }

    /// Write what is pending and stop writing. Before the host lock goes.
    pub(crate) fn close(&self) {
        self.file.close();
    }

    /// Until the file is as it was last told.
    #[cfg(test)]
    pub(super) fn flush(&self) {
        self.file.flush();
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_record;
    use dure_hub_protocol::catalog::{HubBox, SessionPresentation};
    use dure_hub_protocol::offer::HostMachine;

    /// The kept layout of `home`, with a phone paired.
    fn kept_in(home: &Path) -> KeptLayout {
        let kept = KeptLayout::new(home);
        let _ = kept.follow(Switch::On);
        kept
    }

    fn seated(title: &str, state: &str) -> SidebarLayout {
        SidebarLayout {
            placements: HashMap::from([(
                "session-1".to_string(),
                SessionPlacement {
                    desktop: "Workspace".to_string(),
                    project: "dure".to_string(),
                    title: title.to_string(),
                    order: 0,
                    branch: None,
                    presentation: Some(SessionPresentation {
                        agent_id: Some("agent-1".to_string()),
                        display_state: Some(state.to_string()),
                        ..SessionPresentation::default()
                    }),
                },
            )]),
            desktop_order: vec!["Workspace".to_string()],
            ..SidebarLayout::default()
        }
    }

    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        crate::ensure_owner_subdirectory(home.path(), "phone-hub").unwrap();
        home
    }

    /// What the screen published is the catalog's while it is there; only
    /// what holds without it reaches the file and the next host.
    #[test]
    fn the_next_host_reads_what_holds_without_the_screen() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        assert_eq!(kept.layout().get(), seated("Fix the build", "working"));
        kept.close();

        let next = kept_in(&directory);
        let read = next.layout().get();
        assert_eq!(read, seated("Fix the build", "working").kept());
        assert_eq!(read.placements["session-1"].title, "Fix the build");
        assert_eq!(
            read.placements["session-1"]
                .presentation
                .as_ref()
                .and_then(|presentation| presentation.display_state.clone()),
            None
        );
    }

    /// Once the screen is gone the catalog keeps the seats, with no state
    /// the screen observed.
    #[test]
    fn a_screen_that_left_leaves_its_seats_without_their_state() {
        let home = home();
        let kept = kept_in(&home.path().join("phone-hub"));
        kept.publish(seated("Fix the build", "working"));
        kept.screen_left();
        assert_eq!(
            kept.layout().get(),
            seated("Fix the build", "working").kept()
        );
    }

    /// A remote server is kept by its id and name alone, so a phone is still
    /// told it is out of reach. How the screen reaches it (address, user,
    /// key) is the screen's, and never reaches the file. Nor does the account
    /// the app proved, which holds only while the app runs (#2247).
    #[test]
    fn a_remote_server_is_kept_by_its_name_alone() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        let mut layout = seated("Fix the build", "working");
        layout.remote_hosts = serde_json::from_value(serde_json::json!([{
            "id": "gate", "name": "Gate", "host": "gate.invalid", "port": 22, "user": "dev",
            "auth": "key", "secret_id": "secret-1", "key_path": "/keys/gate",
        }]))
        .unwrap();
        let account = HostMachine {
            user: "dev".into(),
            host_key_fingerprints: vec![dure_hub_protocol::fingerprint::of_der(b"its key")],
        };
        layout.box_accounts = vec![HubBox::checked("gate".into(), account).unwrap()];
        kept.publish(layout.clone());
        kept.close();

        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            file["remote_hosts"],
            serde_json::json!([{ "id": "gate", "name": "Gate" }])
        );
        assert!(!file.to_string().contains("SHA256:"), "{file}");
        assert_eq!(kept_in(&directory).layout().get(), layout.kept());
    }

    /// A chat agent the sidebar shows is kept by its ids and the box it runs
    /// on, so a phone that still shows one hears that only the app reaches
    /// it, after a restart too.
    #[test]
    fn the_next_host_reads_the_chat_agents_the_sidebar_shows() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        let mut layout = seated("Fix the build", "working");
        layout.chat_agents = vec![ChatAgent {
            runs_on: Some("gate".into()),
            agent_id: "agent-2".into(),
            backend_profile_id: "remote".into(),
            provider_id: "codex".into(),
            name: None,
            rest: None,
            ended: false,
        }];
        kept.publish(layout.clone());
        kept.close();
        assert_eq!(
            kept_in(&directory).layout().get().chat_agents,
            layout.chat_agents
        );
    }

    /// An app that has not published yet sends the layout it starts with,
    /// which has nothing in it. That never replaces what is kept.
    #[test]
    fn a_layout_nobody_published_never_replaces_the_kept_one() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.publish(SidebarLayout::default());
        kept.close();
        assert_eq!(
            kept_in(&directory).layout().get(),
            seated("Fix the build", "working").kept()
        );
    }

    /// What is published last before the host stops is what the next host
    /// reads: closing writes it first.
    #[test]
    fn closing_writes_what_is_pending() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        for round in 0..50 {
            kept.publish(seated(&format!("Round {round}"), "working"));
        }
        kept.close();
        assert_eq!(
            kept_in(&directory).layout().get().placements["session-1"].title,
            "Round 49"
        );
    }

    #[test]
    fn the_file_is_bounded_by_the_frame_it_reaches_a_phone_in() {
        assert_eq!(
            SidebarLayout::MAX_FILE_BYTES,
            dure_hub_protocol::frame::MAX_CATALOG_BYTES as u64
        );
    }

    /// A file this build cannot read is no layout, not a failure to host.
    #[test]
    fn an_unreadable_file_is_no_layout() {
        let home = home();
        let directory = home.path().join("phone-hub");
        private_record::write_bytes(&directory.join(FILE), b"{\"screen_layout_version\":9}")
            .unwrap();
        assert_eq!(kept_in(&directory).layout().get(), SidebarLayout::default());
    }

    /// A hub whose home is not there yet keeps nothing on disk, and creates
    /// no home: only turning the hub on makes one.
    #[test]
    fn no_home_is_made_to_keep_a_layout() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.close();
        assert!(!directory.exists());
        assert_eq!(kept.layout().get(), seated("Fix the build", "working"));
    }

    /// With no phone left the file goes, and what the attached screen
    /// published stays for a phone paired later, until the screen leaves.
    #[test]
    fn the_file_goes_with_the_last_phone_and_comes_with_the_next() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.flush();
        kept.follow(Switch::Off).unwrap();
        assert!(!directory.join(FILE).exists());
        assert_eq!(kept.layout().get(), seated("Fix the build", "working"));
        kept.publish(seated("Ship it", "working"));
        kept.flush();
        assert!(!directory.join(FILE).exists());

        kept.follow(Switch::On).unwrap();
        kept.close();
        assert_eq!(
            kept_in(&directory).layout().get(),
            seated("Ship it", "working").kept()
        );
    }

    /// Without a phone the sidebar leaves with the screen, from memory too.
    #[test]
    fn without_a_phone_the_sidebar_leaves_with_the_screen() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.follow(Switch::Off).unwrap();
        kept.screen_left();
        assert_eq!(kept.layout().get(), SidebarLayout::default());

        kept.follow(Switch::On).unwrap();
        kept.publish(seated("Fix the build", "working"));
        kept.screen_left();
        kept.follow(Switch::Off).unwrap();
        assert_eq!(kept.layout().get(), SidebarLayout::default());
    }

    /// A home that can't be read for a while takes no seat away.
    #[test]
    fn a_home_that_cannot_be_read_keeps_the_seats() {
        let home = home();
        let kept = kept_in(&home.path().join("phone-hub"));
        kept.publish(seated("Fix the build", "working"));
        kept.flush();
        kept.follow(Switch::Unknown).unwrap();
        kept.publish(seated("Ship it", "working"));
        assert_eq!(kept.layout().get(), seated("Ship it", "working"));
        kept.screen_left();
        assert_eq!(kept.layout().get(), seated("Ship it", "working").kept());
        kept.follow(Switch::On).unwrap();
        assert_eq!(kept.layout().get(), seated("Ship it", "working").kept());
        kept.close();
        assert_eq!(
            kept_in(&home.path().join("phone-hub")).layout().get(),
            seated("Ship it", "working").kept()
        );
    }

    /// A sidebar that can't be written leaves the last one, which a phone is
    /// better off with than with none, until there is no phone.
    #[cfg(unix)]
    #[test]
    fn a_sidebar_that_cannot_be_written_leaves_the_last_one() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = home();
        let directory = home.path().join("phone-hub");
        let mode = |mode| {
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let kept = kept_in(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.flush();
        mode(0o500);
        kept.publish(seated("Ship it", "working"));
        kept.flush();
        drop(kept);
        mode(0o700);
        let next = kept_in(&directory);
        assert_eq!(
            next.layout().get(),
            seated("Fix the build", "working").kept()
        );
        next.follow(Switch::Off).unwrap();
        assert!(!directory.join(FILE).exists());
    }
}
