//! The sidebar layout this hub keeps for its phones (#1246).
//!
//! A phone remembers the last layout a computer sent and draws only the rows
//! it seats. The screen publishes the layout while the app is open. Once the
//! screen is gone nobody sends it again until the app opens, and a backend
//! that restarts meanwhile would have none to send. So this hub keeps what
//! holds without a screen (`SidebarLayout::kept`): in memory for its catalog,
//! and in [`FILE`] in its home for the next host. The catalog then seats the
//! agents the screen never saw (`dure_phone_hub::seats`).
//!
//! Only the holder of the host lock opens it. A thread of its own writes the
//! file, so what publishes never waits on the disk, and [`KeptLayout::close`]
//! writes what is pending before the lock goes.

use crate::{ControlPlaneError, private_record};
use dure_phone_hub::layout::{ChatAgent, LayoutState, RemoteHost, SessionPlacement, SidebarLayout};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// The kept layout's file in the hub's home.
pub(crate) const FILE: &str = "screen-layout.json";
const VERSION: u16 = 1;
/// The largest file read: a kept layout reaches a phone in one catalog frame
/// (`dure_hub_protocol::frame::MAX_CATALOG_BYTES`), so it is never larger.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The file: the kept seats, the group order, each remote box by its id and
/// name, and each chat agent by its ids. Unknown fields are ignored, so a
/// later field needs no new version.
#[derive(Deserialize, Serialize)]
struct KeptFile {
    screen_layout_version: u16,
    placements: HashMap<String, SessionPlacement>,
    desktop_order: Vec<String>,
    #[serde(default)]
    remote_hosts: Vec<RemoteHost>,
    #[serde(default)]
    chat_agents: Vec<ChatAgent>,
}

pub(crate) struct KeptLayout {
    layout: Arc<LayoutState>,
    writer: Arc<Writer>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// Writes the newest kept layout, one at a time.
struct Writer {
    path: PathBuf,
    pending: Mutex<Pending>,
    wake: Condvar,
}

#[derive(Default)]
struct Pending {
    /// The kept layout to write next. A newer one replaces it unwritten.
    next: Option<SidebarLayout>,
    /// The last kept layout handed to the file, so an unchanged one is not
    /// written again: the screen publishes on every live change. None once a
    /// write failed or the home is a new one, so the next publish writes again.
    queued: Option<SidebarLayout>,
    /// The kept layout whose write failed, if nothing newer came since. It
    /// is tried once more before the host lock goes.
    unwritten: Option<SidebarLayout>,
    closed: bool,
}

impl KeptLayout {
    /// The layout kept in the hub's `home`, or none.
    pub(crate) fn open(home: &Path) -> Self {
        let path = home.join(FILE);
        let kept = read(&path).unwrap_or_else(|error| {
            eprintln!("[phone-hub] Could not read the kept sidebar layout: {error}");
            SidebarLayout::default()
        });
        let layout = Arc::new(LayoutState::default());
        layout.set(kept.clone());
        let writer = Arc::new(Writer {
            path,
            pending: Mutex::new(Pending {
                queued: Some(kept),
                ..Pending::default()
            }),
            wake: Condvar::new(),
        });
        let thread = std::thread::Builder::new()
            .name("phone-hub-kept-layout".to_string())
            .spawn({
                let writer = Arc::clone(&writer);
                move || writer.run()
            })
            .inspect_err(|error| {
                eprintln!("[phone-hub] Could not start writing the sidebar layout: {error}");
            })
            .ok();
        Self {
            layout,
            writer,
            thread: Mutex::new(thread),
        }
    }

    /// The layout the hub's catalog reads.
    pub(crate) fn layout(&self) -> Arc<LayoutState> {
        Arc::clone(&self.layout)
    }

    /// The screen published `layout`. One with no group and no seat is the
    /// one an app starts with before its screen published anything, and
    /// never replaces what is kept.
    pub(crate) fn publish(&self, layout: SidebarLayout) {
        if !layout.is_published() {
            return;
        }
        let kept = layout.kept();
        self.layout.publish(layout);
        self.writer.queue(kept);
    }

    /// The screen is gone: only what holds without it is kept.
    pub(crate) fn screen_left(&self) {
        self.layout.set(self.layout.get().kept());
    }

    /// The home is a new one, without this hub's file: write what is kept.
    pub(crate) fn home_is_new(&self) {
        self.writer.pending().queued = None;
        let layout = self.layout.get();
        if layout.is_published() {
            self.writer.queue(layout.kept());
        }
    }

    /// Write what is pending and stop writing. Before the host lock goes.
    pub(crate) fn close(&self) {
        self.writer.close();
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
        // The next host reads the file: what no writer thread wrote, or a
        // write that failed, is written now.
        let left = {
            let mut pending = self.writer.pending();
            pending.next.take().or_else(|| pending.unwritten.take())
        };
        if let Some(kept) = left {
            self.writer.write(&kept);
        }
    }
}

impl Drop for KeptLayout {
    fn drop(&mut self) {
        self.close();
    }
}

impl Writer {
    fn pending(&self) -> MutexGuard<'_, Pending> {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn queue(&self, kept: SidebarLayout) {
        let mut pending = self.pending();
        if pending.closed || pending.queued.as_ref() == Some(&kept) {
            return;
        }
        pending.queued = Some(kept.clone());
        pending.unwritten = None;
        pending.next = Some(kept);
        self.wake.notify_one();
    }

    fn close(&self) {
        self.pending().closed = true;
        self.wake.notify_one();
    }

    fn run(&self) {
        loop {
            let next = {
                let mut pending = self.pending();
                loop {
                    if let Some(next) = pending.next.take() {
                        break Some(next);
                    }
                    if pending.closed {
                        break None;
                    }
                    pending = self
                        .wake
                        .wait(pending)
                        .unwrap_or_else(|error| error.into_inner());
                }
            };
            let Some(kept) = next else {
                return;
            };
            if !self.write(&kept) {
                let mut pending = self.pending();
                pending.queued = None;
                if pending.next.is_none() {
                    pending.unwritten = Some(kept);
                }
            }
        }
    }

    /// Write `kept`, and say whether it was written.
    fn write(&self, kept: &SidebarLayout) -> bool {
        write(&self.path, kept)
            .inspect_err(|error| {
                eprintln!("[phone-hub] Could not keep the sidebar layout: {error}");
            })
            .is_ok()
    }
}

fn read(path: &Path) -> Result<SidebarLayout, ControlPlaneError> {
    let Some(bytes) = private_record::read_bounded(path, MAX_FILE_BYTES)? else {
        return Ok(SidebarLayout::default());
    };
    let file: KeptFile = serde_json::from_slice(&bytes)
        .map_err(|_| ControlPlaneError::Invalid("the kept sidebar layout is not readable"))?;
    if file.screen_layout_version != VERSION {
        return Err(ControlPlaneError::Invalid(
            "the kept sidebar layout has another version",
        ));
    }
    Ok(SidebarLayout {
        placements: file.placements,
        desktop_order: file.desktop_order,
        remote_hosts: file.remote_hosts,
        chat_agents: file.chat_agents,
    })
}

fn write(path: &Path, kept: &SidebarLayout) -> Result<(), ControlPlaneError> {
    private_record::write(
        path,
        &KeptFile {
            screen_layout_version: VERSION,
            placements: kept.placements.clone(),
            desktop_order: kept.desktop_order.clone(),
            remote_hosts: kept.remote_hosts.clone(),
            chat_agents: kept.chat_agents.clone(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::SessionPresentation;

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
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        assert_eq!(kept.layout().get(), seated("Fix the build", "working"));
        kept.close();

        let next = KeptLayout::open(&directory);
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
        let kept = KeptLayout::open(&home.path().join("phone-hub"));
        kept.publish(seated("Fix the build", "working"));
        kept.screen_left();
        assert_eq!(
            kept.layout().get(),
            seated("Fix the build", "working").kept()
        );
    }

    /// A remote server is kept by its id and name alone, so a phone is still
    /// told it is out of reach. How the screen reaches it (address, user,
    /// key) is the screen's, and never reaches the file.
    #[test]
    fn a_remote_server_is_kept_by_its_name_alone() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        let mut layout = seated("Fix the build", "working");
        layout.remote_hosts = serde_json::from_value(serde_json::json!([{
            "id": "gate", "name": "Gate", "host": "gate.invalid", "port": 22, "user": "dev",
            "auth": "key", "secret_id": "secret-1", "key_path": "/keys/gate",
        }]))
        .unwrap();
        kept.publish(layout.clone());
        kept.close();

        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(directory.join(FILE)).unwrap()).unwrap();
        assert_eq!(
            file["remote_hosts"],
            serde_json::json!([{ "id": "gate", "name": "Gate" }])
        );
        assert_eq!(KeptLayout::open(&directory).layout().get(), layout.kept());
    }

    /// A chat agent the sidebar shows is kept by its ids and the box it runs
    /// on, so a phone that still shows one hears that only the app reaches
    /// it, after a restart too.
    #[test]
    fn the_next_host_reads_the_chat_agents_the_sidebar_shows() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        let mut layout = seated("Fix the build", "working");
        layout.chat_agents = vec![ChatAgent {
            runs_on: Some("gate".into()),
            agent_id: "agent-2".into(),
            backend_profile_id: "remote".into(),
            provider_id: "codex".into(),
            name: None,
        }];
        kept.publish(layout.clone());
        kept.close();
        assert_eq!(
            KeptLayout::open(&directory).layout().get().chat_agents,
            layout.chat_agents
        );
    }

    /// An app that has not published yet sends the layout it starts with,
    /// which has nothing in it. That never replaces what is kept.
    #[test]
    fn a_layout_nobody_published_never_replaces_the_kept_one() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.publish(SidebarLayout::default());
        kept.close();
        assert_eq!(
            KeptLayout::open(&directory).layout().get(),
            seated("Fix the build", "working").kept()
        );
    }

    /// What is published last before the host stops is what the next host
    /// reads: closing writes it first.
    #[test]
    fn closing_writes_what_is_pending() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        for round in 0..50 {
            kept.publish(seated(&format!("Round {round}"), "working"));
        }
        kept.close();
        assert_eq!(
            KeptLayout::open(&directory).layout().get().placements["session-1"].title,
            "Round 49"
        );
    }

    /// Only a layout that changed what is kept is written again: the screen
    /// publishes on every live change.
    #[test]
    fn a_live_change_alone_is_not_written_again() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.close();
        let written = std::fs::metadata(directory.join(FILE))
            .unwrap()
            .modified()
            .unwrap();

        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "idle"));
        kept.close();
        assert_eq!(
            std::fs::metadata(directory.join(FILE))
                .unwrap()
                .modified()
                .unwrap(),
            written
        );
    }

    #[test]
    fn the_file_is_bounded_by_the_frame_it_reaches_a_phone_in() {
        assert_eq!(
            MAX_FILE_BYTES,
            dure_hub_protocol::frame::MAX_CATALOG_BYTES as u64
        );
    }

    /// Until the writer has failed to write: the home is not there.
    fn after_a_failed_write(kept: &KeptLayout) {
        for _ in 0..500 {
            if kept.writer.pending().unwritten.is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the write never failed");
    }

    /// A write that failed is not taken for written: the same layout
    /// published again is written then.
    #[test]
    fn a_failed_write_is_written_with_the_next_publish() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        after_a_failed_write(&kept);

        crate::ensure_owner_subdirectory(home.path(), "phone-hub").unwrap();
        kept.publish(seated("Fix the build", "idle"));
        // Before close, which tries a failed write again by itself.
        let written = (0..500).any(|_| {
            let written = read(&directory.join(FILE))
                .is_ok_and(|layout| layout == seated("Fix the build", "working").kept());
            if !written {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            written
        });
        assert!(written, "the next publish did not write the layout");
    }

    /// A write that failed is tried once more before the host lets go, so
    /// the next host reads it.
    #[test]
    fn closing_tries_a_failed_write_again() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        after_a_failed_write(&kept);

        crate::ensure_owner_subdirectory(home.path(), "phone-hub").unwrap();
        kept.close();
        assert_eq!(
            KeptLayout::open(&directory).layout().get(),
            seated("Fix the build", "working").kept()
        );
    }

    /// A writer thread that could not start wrote nothing: closing writes the
    /// newest layout, so the next host reads it.
    #[test]
    fn closing_writes_what_no_writer_thread_wrote() {
        let home = home();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout {
            layout: Arc::default(),
            writer: Arc::new(Writer {
                path: directory.join(FILE),
                pending: Mutex::default(),
                wake: Condvar::new(),
            }),
            thread: Mutex::new(None),
        };
        kept.publish(seated("Fix the build", "working"));
        kept.close();
        assert_eq!(
            read(&directory.join(FILE)).unwrap(),
            seated("Fix the build", "working").kept()
        );
    }

    /// A file this build cannot read is no layout, not a failure to host.
    #[test]
    fn an_unreadable_file_is_no_layout() {
        let home = home();
        let directory = home.path().join("phone-hub");
        private_record::write_bytes(&directory.join(FILE), b"{\"screen_layout_version\":9}")
            .unwrap();
        assert_eq!(
            KeptLayout::open(&directory).layout().get(),
            SidebarLayout::default()
        );
    }

    /// A hub whose home is not there yet keeps nothing on disk, and creates
    /// no home: only turning the hub on makes one.
    #[test]
    fn no_home_is_made_to_keep_a_layout() {
        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("phone-hub");
        let kept = KeptLayout::open(&directory);
        kept.publish(seated("Fix the build", "working"));
        kept.close();
        assert!(!directory.exists());
        assert_eq!(kept.layout().get(), seated("Fix the build", "working"));
    }
}
