//! What this desktop answers for a hub its backend hosts
//! (`dure_phone_hub::screen_link`).
//!
//! The hub names a remote box by its id in the layout this app published, and
//! a backend by its profile. This app signs in to both, as it does for its own
//! views (`desktop_host`).

use super::desktop_host::{gateway_within, paste_within, remembered_boxes};
use dure_hub_protocol::session_file::SessionFileResult;
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_phone_hub::agent_chat::ChatBackend;
use dure_phone_hub::host::RemoteBoxes;
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::screen_link::screen::Answers;
use dure_phone_hub::screen_link::{chats, key_asks, remote_boxes, wire};
use dure_phone_hub::ssh_key_asks::KeyAnswers;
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
    /// Answers a phone's answer to a server key that waits on the person.
    pub key_answers: Box<dyn KeyAnswers>,
}

impl ScreenAnswers {
    fn remote_host(&self, host_id: &str) -> Result<RemoteHost, String> {
        self.layout
            .remote_host(host_id)
            // Removed, or the main window has not published its sidebar yet.
            .ok_or_else(|| "Dure does not show this server right now".to_string())
    }
}

impl Answers for ScreenAnswers {
    fn serves(&self) -> Vec<String> {
        [
            wire::REMOTE_ATTACH,
            wire::REMOTE_PASTE,
            wire::CHAT_REQUEST,
            wire::CHAT_WATCH,
            wire::SSH_KEY_ANSWER,
        ]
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
            // Only for one of this app's own Hosts, whatever the hub checked:
            // `remote_host` reads the layout this app published, and
            // `paste_within` refuses a Host whose key is not pinned.
            wire::REMOTE_PASTE => {
                remote_boxes::answer_paste(stream, |host_id, fence, image, picture, within| {
                    match self.remote_host(host_id) {
                        Ok(host) => paste_within(&host, fence, image, picture, within),
                        Err(detail) => SessionFileResult::refused(detail),
                    }
                });
            }
            wire::CHAT_REQUEST => chats::answer_request(stream, self.chats.as_ref()),
            wire::CHAT_WATCH => chats::answer_watch(stream, self.chats.as_ref()),
            wire::SSH_KEY_ANSWER => {
                key_asks::answer_key(stream, |answer| self.key_answers.answer(answer));
            }
            // The hub asks only for what `serves` names.
            _ => {}
        }
    }

    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<Vec<HubCatalogEntry>, String> {
        remembered_boxes().catalog(&self.remote_host(host_id)?, within)
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        (self.widths)(snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_phone_hub::agent_chat::{BackendFailure, ChatChanges};
    use dure_phone_hub::layout::SidebarLayout;
    use serde_json::{json, Value};
    use std::net::TcpListener;
    use std::process::Command;
    use std::time::Instant;

    const PORT: &str = "DURE_TEST_SILENT_SSH_PORT";

    struct NoKeyAnswers;

    impl KeyAnswers for NoKeyAnswers {
        fn answer(
            &self,
            _: &dure_hub_protocol::ssh_key_ask::SshKeyAnswer,
        ) -> dure_hub_protocol::ssh_key_ask::HubSshKeyAnswerResult {
            unreachable!("no key is answered")
        }
    }

    struct NoChats;

    impl ChatBackend for NoChats {
        fn request(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: Duration,
            _: Option<dure_app::AgentInputOriginV1>,
        ) -> Result<Value, BackendFailure> {
            unreachable!("no chat is asked")
        }

        fn subscribe(&self, _: &str, _: Value, _: Duration) -> Result<ChatChanges, BackendFailure> {
            unreachable!("no chat is watched")
        }
    }

    /// A paste is answered only for a Host this app shows, whatever the hub
    /// checked; one this app's key does not pin is refused when its connection
    /// is built (`remote_hmux`'s `an_unpinned_catalog_target_fails_before_authentication`).
    #[test]
    fn a_paste_for_a_host_this_app_does_not_show_is_refused() {
        use dure_hub_protocol::{frame, session_file::MAX_RESULT_BYTES};
        use std::io::Write as _;
        let screen = ScreenAnswers {
            layout: Arc::new(LayoutState::default()),
            chats: Arc::new(NoChats),
            widths: Box::new(|_| {}),
            key_answers: Box::new(NoKeyAnswers),
        };
        // A PNG's signature and the header of a 64×64 image.
        let mut picture = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        picture.extend_from_slice(&64_u32.to_be_bytes());
        picture.extend_from_slice(&64_u32.to_be_bytes());
        picture.extend_from_slice(&[8, 6, 0, 0, 0]);
        let question = wire::RemotePasteRequest {
            host_id: "elsewhere".into(),
            expected_fence: hmux_client::SessionFence {
                workspace_id: "workspace".into(),
                session_id: "session".into(),
                runner_principal: "user".into(),
                runner_instance: "runner".into(),
                channel_epoch: 1,
                host_instance_id: "host".into(),
                terminal_epoch: "terminal".into(),
            },
            image: dure_hub_protocol::prompt_image::PromptImageHeader {
                media_type: "image/png".into(),
                bytes: picture.len() as u64,
            },
            within_ms: 5_000,
        };
        let (mut hub_end, screen_end) = UnixStream::pair().unwrap();
        hub_end
            .write_all(&frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap())
            .unwrap();
        hub_end
            .write_all(&frame::encode_bytes(&picture, picture.len()).unwrap())
            .unwrap();
        screen.answer(wire::REMOTE_PASTE, screen_end);
        let answer: SessionFileResult = frame::read(&mut hub_end, MAX_RESULT_BYTES).unwrap();
        assert_eq!(
            answer,
            SessionFileResult::refused("Dure does not show this server right now")
        );
    }

    /// A server that takes the connection and never speaks holds the hub for as
    /// long as the hub said, not for the app's own 15 s.
    #[test]
    fn a_silent_server_is_given_up_in_the_time_the_hub_gives() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir(&ssh).unwrap();
        let made = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(ssh.join("id_ed25519"))
            .status()
            .unwrap();
        assert!(made.success());
        // Connections wait in its backlog: it never accepts one.
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let key = std::fs::read_to_string(ssh.join("id_ed25519.pub")).unwrap();
        let known_hosts = ssh.join("known_hosts");
        std::fs::write(&known_hosts, format!("[127.0.0.1]:{port} {key}")).unwrap();
        // OpenSSH finds its default known_hosts through the account, not HOME.
        std::fs::write(
            ssh.join("config"),
            format!("UserKnownHostsFile \"{}\"\n", known_hosts.display()),
        )
        .unwrap();

        // The SSH config and the key are read from the home, so the app runs
        // in this one.
        let asked = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "hub::screen_answers::tests::silent_server_child"])
            .args(["--ignored", "--nocapture"])
            .env("HOME", home.path())
            .env(PORT, port.to_string())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&asked.stdout);
        assert!(
            asked.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&asked.stderr)
        );
    }

    #[test]
    #[ignore = "run by a_silent_server_is_given_up_in_the_time_the_hub_gives"]
    fn silent_server_child() {
        let port: u16 = std::env::var(PORT).unwrap().parse().unwrap();
        let host = json!({
            "id": "gate", "name": "Gate", "host": "127.0.0.1", "port": port,
            "user": "dev", "auth": "key", "secret_id": null, "key_path": "~/.ssh/id_ed25519",
        });
        let layout = LayoutState::default();
        layout.set(SidebarLayout {
            remote_hosts: vec![serde_json::from_value(host).unwrap()],
            ..Default::default()
        });
        let screen = ScreenAnswers {
            layout: Arc::new(layout),
            chats: Arc::new(NoChats),
            widths: Box::new(|_| {}),
            key_answers: Box::new(NoKeyAnswers),
        };
        let within = Duration::from_secs(1);
        let asked = Instant::now();
        let listed = screen.remote_rows("gate", within);
        let took = asked.elapsed();
        assert!(listed.is_err(), "{listed:?}");
        // Sooner, it was refused before it was asked.
        assert!((within..within * 8).contains(&took), "{took:?}: {listed:?}");
    }
}
