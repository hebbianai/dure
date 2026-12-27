//! The desktop's screen, as this backend's hub reaches it.
//!
//! The link itself is `dure_phone_hub::screen_link`. This binds its socket in
//! the backend's runtime root, beside the control-plane socket of the same
//! generation, and keeps what the screen publishes.

use super::alerts::AlertOwner;
use super::kept_boxes::KeptBoxes;
use super::kept_layout::KeptLayout;
use crate::ControlPlaneError;
#[cfg(unix)]
use crate::backend_log::{
    self,
    event::{Reason, SystemRefusal as _, screen_socket_failed},
};
use crate::backend_runtime_root::BackendRuntimeRoot;
#[cfg(unix)]
use crate::private_driver_socket::bind_endpoint;
use crate::private_driver_socket::cleanup_socket;
#[cfg(unix)]
use dure_backend_client::local_stream::LocalListener;
use dure_hub_protocol::folder_question::HubFolderQuestion;
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::ssh_key_ask::HubSshKeyAsk;
use dure_phone_hub::alerts::AlertRules;
use dure_phone_hub::box_access::BoxAccess;
use dure_phone_hub::folder_questions::FolderQuestionState;
use dure_phone_hub::layout::SidebarLayout;
use dure_phone_hub::screen_link::hub::{HubLink, Published};
use dure_phone_hub::ssh_key_asks::KeyAskState;
use dure_phone_hub::start_agent::LaunchOfferState;
use dure_phone_hub::terminal_width::TerminalWidths;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
use tokio::task::JoinHandle;

/// How long the listener rests after a connection it could not take, such as
/// when the process has no descriptor left.
#[cfg(unix)]
const ACCEPT_REST: Duration = Duration::from_millis(100);

/// What the screen published, for the phones.
pub(super) struct FromScreen {
    kept: Arc<KeptLayout>,
    /// How the sidebar's remote boxes are reached. It stays when the screen
    /// leaves, for the hub to reach them then.
    boxes: Arc<KeptBoxes>,
    pub(super) launch: Arc<LaunchOfferState>,
    /// The server keys that wait on the person. Only the screen answers them.
    pub(super) key_asks: Arc<KeyAskState>,
    /// The starts that wait for the person to trust their folder. Only the
    /// screen writes that trust.
    pub(super) folder_questions: Arc<FolderQuestionState>,
    /// The alert owner, whose record keeps the person's rules.
    alerts: Arc<AlertOwner>,
}

impl Published for FromScreen {
    fn layout(&self, layout: SidebarLayout, box_access: Vec<BoxAccess>) {
        // As for the sidebar: the one an app starts with says nothing yet.
        if layout.is_published() {
            self.boxes.tell(box_access);
        }
        self.kept.publish(layout);
    }

    fn launch_offer(&self, offer: HubLaunchOffer) {
        self.launch.set(offer);
    }

    fn alert_rules(&self, rules: AlertRules) {
        self.alerts.follow_rules(rules);
    }

    fn ssh_key_asks(&self, asks: Vec<HubSshKeyAsk>) {
        self.key_asks.set(asks);
    }

    fn folder_questions(&self, questions: Vec<HubFolderQuestion>) {
        self.folder_questions.set(questions);
    }

    /// Only the screen can start an agent, answer a key or trust a folder. Its layout still
    /// says where the person put each row.
    fn screen_left(&self) {
        self.kept.screen_left();
        self.alerts.screen_left();
        self.launch.clear();
        self.key_asks.clear();
        self.folder_questions.clear();
    }
}

pub(super) struct ScreenHost {
    pub(super) link: Arc<HubLink>,
    pub(super) published: Arc<FromScreen>,
    pub(super) widths: Arc<TerminalWidths>,
    /// This backend's generation, which the screen's hello names.
    generation: String,
    runtime_root: BackendRuntimeRoot,
    /// In the runtime root itself. A dialer gets its short address.
    path: PathBuf,
    listening: Option<JoinHandle<()>>,
}

impl ScreenHost {
    /// The screen's layout goes to `kept`, how its remote boxes are reached to
    /// `boxes`, and the person's alert rules to `alerts`.
    pub(super) fn new(
        runtime_root: BackendRuntimeRoot,
        generation: &str,
        kept: Arc<KeptLayout>,
        boxes: Arc<KeptBoxes>,
        alerts: Arc<AlertOwner>,
    ) -> Self {
        let digest = format!("{:x}", Sha256::digest(generation.as_bytes()));
        let path = runtime_root
            .durable()
            .join(format!("ph.{}.sock", &digest[..32]));
        let published = Arc::new(FromScreen {
            kept,
            boxes,
            launch: Arc::default(),
            key_asks: Arc::default(),
            folder_questions: Arc::default(),
            alerts,
        });
        let widths = Arc::new(TerminalWidths::default());
        Self {
            link: HubLink::new(
                generation.to_string(),
                published.clone(),
                Arc::clone(&widths),
            ),
            published,
            widths,
            generation: generation.to_string(),
            runtime_root,
            path,
            listening: None,
        }
    }

    /// The address to dial now. The OS reaps the temporary tree it is in, so
    /// each one handed out is proven again.
    fn address(&self) -> Result<PathBuf, ControlPlaneError> {
        self.runtime_root.address_for(&self.path)
    }

    /// The phones' screen has no link on Windows yet, so there is nowhere to
    /// dial.
    #[cfg(windows)]
    pub(super) fn listen(&mut self) {}

    /// Listen for the screen, if this does not yet.
    #[cfg(unix)]
    pub(super) fn listen(&mut self) {
        if self
            .listening
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        // A socket this generation left behind is nobody's.
        cleanup_socket(&self.path);
        let bound = self
            .address()
            .map_err(|error| screen_socket_failed(None, error.system_code()))
            .and_then(|address| {
                bind_endpoint(&address).map_err(|code| screen_socket_failed(Reason::of(code), None))
            });
        match bound {
            Ok(listener) => {
                self.listening = Some(tokio::spawn(accept(listener, Arc::clone(&self.link))));
            }
            Err(failed) => backend_log::record(failed),
        }
    }

    /// As `phone_hub.status` tells it: where to dial, the generation to name
    /// there, and whether a screen is attached. Null while there is nowhere to
    /// dial.
    pub(super) fn status(&self) -> Value {
        self.listening
            .as_ref()
            .and_then(|_| self.address().ok())
            .map_or(
                Value::Null,
                |socket| json!({ "socket": socket, "generation": self.generation, "attached": self.link.attached() }),
            )
    }

    /// Take no screen any more. Every question that waits is answered at once.
    pub(super) fn close(&mut self) {
        if let Some(listening) = self.listening.take() {
            listening.abort();
            cleanup_socket(&self.path);
        }
        self.link.close();
    }
}

impl Drop for ScreenHost {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(unix)]
async fn accept(listener: LocalListener, link: Arc<HubLink>) {
    loop {
        let Ok(stream) = listener.accept().await else {
            tokio::time::sleep(ACCEPT_REST).await;
            continue;
        };
        let Ok(stream) = stream.check().await else {
            continue;
        };
        let Ok(stream) = stream.into_std() else {
            continue;
        };
        if stream.set_nonblocking(false).is_ok() {
            let link = Arc::clone(&link);
            // Without a thread for it the connection closes, and the app dials
            // again.
            let _ = std::thread::Builder::new().spawn(move || link.serve(stream));
        }
    }
}
