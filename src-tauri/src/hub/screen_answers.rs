//! What this desktop answers for a hub its backend hosts
//! (`dure_phone_hub::screen_link`).
//!
//! The hub names a remote box by its id in the layout this app published, and
//! a backend by its profile. The credentials and routes to both stay here: they
//! are the ones the app uses for its own views (`desktop_host`).

use super::desktop_host::{gateway_within, ThisDesktop};
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_phone_hub::agent_chat::ChatBackend;
use dure_phone_hub::host::RemoteBoxes;
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::screen_link::screen::Answers;
use dure_phone_hub::screen_link::{chats, remote_boxes, wire};
use dure_phone_hub::terminal_width::Snapshot;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

/// This app as the screen of its backend's hub.
pub struct ScreenAnswers {
    /// What the main window published: the remote boxes it shows.
    pub layout: Arc<LayoutState>,
    /// The backends this app reaches.
    pub chats: Arc<dyn ChatBackend>,
    /// Shows the phones' terminal widths.
    pub widths: Box<dyn Fn(Snapshot) + Send + Sync>,
}

impl ScreenAnswers {
    fn remote_host(&self, host_id: &str) -> Result<RemoteHost, String> {
        self.layout
            .remote_host(host_id)
            .ok_or_else(|| "Dure no longer shows this server".to_string())
    }
}

impl Answers for ScreenAnswers {
    fn serves(&self) -> Vec<String> {
        [wire::REMOTE_ATTACH, wire::CHAT_REQUEST, wire::CHAT_WATCH]
            .map(String::from)
            .into()
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        match serves {
            wire::REMOTE_ATTACH => {
                remote_boxes::answer_attach(stream, |host_id, writable, within| {
                    gateway_within(&self.remote_host(host_id)?, writable, within)
                });
            }
            wire::CHAT_REQUEST => chats::answer_request(stream, self.chats.as_ref()),
            wire::CHAT_WATCH => chats::answer_watch(stream, self.chats.as_ref()),
            // The hub asks only for what `serves` names.
            _ => {}
        }
    }

    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<Vec<HubCatalogEntry>, String> {
        ThisDesktop.catalog(&self.remote_host(host_id)?, within)
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        (self.widths)(snapshot);
    }
}
