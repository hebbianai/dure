//! What this desktop answers for a hub its backend hosts
//! (`dure_phone_hub::screen_link`).
//!
//! The hub names a remote box by its id in the layout this app published, and
//! a backend by its profile. This app signs in to both, as it does for its own
//! views (`desktop_host`).

use super::desktop_host::{gateway_within, paste_listed, remembered_boxes};
use dure_hub_protocol::session_file::SessionFileResult;
use dure_phone_hub::agent_chat::ChatBackend;
use dure_phone_hub::folder_questions::FolderAnswers;
use dure_phone_hub::host::{ListedBox, RemoteBoxes};
use dure_phone_hub::layout::{LayoutState, RemoteHost};
use dure_phone_hub::screen_link::screen::Answers;
use dure_phone_hub::screen_link::server_messages::{self, ServerMessages};
use dure_phone_hub::screen_link::LinkStream;
use dure_phone_hub::screen_link::{chats, folder_questions, key_asks, remote_boxes, wire};
use dure_phone_hub::ssh_key_asks::KeyAnswers;
use dure_phone_hub::terminal_width::Snapshot;
use std::sync::Arc;
use std::time::Duration;

/// This app as the screen of its backend's hub.
pub struct ScreenAnswers {
    /// What the main window published: the remote boxes it shows.
    pub layout: Arc<LayoutState>,
    /// The backends this app reaches.
    pub chats: Arc<dyn ChatBackend>,
    /// What agents on those servers say to the person.
    pub servers: Box<dyn ServerMessages>,
    /// Shows the phones' terminal widths.
    pub widths: Box<dyn Fn(Snapshot) + Send + Sync>,
    /// Answers a phone's answer to a server key that waits on the person.
    pub key_answers: Box<dyn KeyAnswers>,
    /// Answers a phone's answer to whether a folder may be trusted.
    pub folder_answers: Box<dyn FolderAnswers>,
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
            wire::SERVER_MESSAGES,
            wire::SERVER_MESSAGES_WATCH,
            wire::SERVER_MESSAGES_READS,
            wire::SERVER_MESSAGES_ANSWERS,
            wire::SSH_KEY_ANSWER,
            wire::FOLDER_ANSWER,
        ]
        .map(String::from)
        .into()
    }

    fn answer(&self, serves: &str, stream: LinkStream) {
        match serves {
            wire::REMOTE_ATTACH => {
                remote_boxes::answer_attach(stream, |host_id, writable, within, permission| {
                    gateway_within(&self.remote_host(host_id)?, writable, within, permission)
                });
            }
            // Only for one of this app's own Hosts and a session it lists,
            // whatever the hub checked: `remote_host` reads the layout this app
            // published, `paste_listed` its rows, and building the connection
            // refuses a Host whose key is not pinned.
            wire::REMOTE_PASTE => {
                remote_boxes::answer_paste(
                    stream,
                    |host_id, target, image, picture, within, permission| match self
                        .remote_host(host_id)
                    {
                        Ok(host) => paste_listed(&host, target, image, picture, within, permission),
                        Err(detail) => SessionFileResult::refused(detail),
                    },
                );
            }
            wire::CHAT_REQUEST => chats::answer_request(stream, self.chats.as_ref()),
            wire::CHAT_WATCH => chats::answer_watch(stream, self.chats.as_ref()),
            wire::SERVER_MESSAGES => {
                server_messages::answer_request(stream, self.servers.as_ref());
            }
            wire::SERVER_MESSAGES_WATCH => {
                server_messages::answer_watch(stream, self.servers.as_ref());
            }
            wire::SSH_KEY_ANSWER => {
                key_asks::answer_key(stream, |answer, permission| {
                    self.key_answers.answer(answer, permission)
                });
            }
            wire::FOLDER_ANSWER => {
                folder_questions::answer_folder(stream, |answer, phone, permission| {
                    self.folder_answers.answer(answer, phone, permission)
                });
            }
            // The hub asks only for what `serves` names.
            _ => {}
        }
    }

    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String> {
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
    #[cfg(unix)]
    use dure_phone_hub::layout::SidebarLayout;
    #[cfg(unix)]
    use serde_json::json;
    use serde_json::Value;
    #[cfg(unix)]
    use std::net::TcpListener;
    #[cfg(unix)]
    use std::process::Command;
    #[cfg(unix)]
    use std::time::Instant;

    #[cfg(unix)]
    const PORT: &str = "DURE_TEST_SILENT_SSH_PORT";

    struct NoKeyAnswers;

    impl KeyAnswers for NoKeyAnswers {
        fn answer(
            &self,
            _: &dure_hub_protocol::ssh_key_ask::SshKeyAnswer,
            _: &dure_phone_hub::permission::PhonePermission,
        ) -> dure_hub_protocol::ssh_key_ask::HubSshKeyAnswerResult {
            unreachable!("no key is answered")
        }
    }

    impl FolderAnswers for NoKeyAnswers {
        fn answer(
            &self,
            _: &dure_hub_protocol::folder_question::FolderAnswer,
            _: &dure_phone_hub::folder_questions::AnsweringPhone,
            _: &dure_phone_hub::permission::PhonePermission,
        ) -> dure_hub_protocol::folder_question::HubFolderAnswerResult {
            unreachable!("no folder is answered")
        }
    }

    struct NoServers;

    impl ServerMessages for NoServers {
        fn request(
            &self,
            _: &str,
            _: &str,
            _: Value,
            _: Duration,
            _: dure_phone_hub::permission::Asks<'_>,
        ) -> Result<Value, BackendFailure> {
            unreachable!("no server is asked")
        }

        fn changes(&self, _: &str, _: Duration) -> Result<ChatChanges, BackendFailure> {
            unreachable!("no server is watched")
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
            _: Option<dure_phone_hub::agent_chat::ChatHint>,
            _: dure_phone_hub::permission::Asks<'_>,
        ) -> Result<Value, BackendFailure> {
            unreachable!("no chat is asked")
        }

        fn subscribe(&self, _: &str, _: Value, _: Duration) -> Result<ChatChanges, BackendFailure> {
            unreachable!("no chat is watched")
        }
    }

    /// A paste is answered only for a Host this app shows, whatever the hub
    /// checked. A session it does not list is refused by `paste_listed`, and
    /// a Host whose key is not pinned when its connection is built
    /// (`remote_hmux`'s `an_unpinned_catalog_target_fails_before_authentication`).
    #[test]
    fn a_paste_for_a_host_this_app_does_not_show_is_refused() {
        use dure_hub_protocol::{frame, session_file::MAX_RESULT_BYTES};
        use std::io::Write as _;
        let screen = ScreenAnswers {
            layout: Arc::new(LayoutState::default()),
            chats: Arc::new(NoChats),
            servers: Box::new(NoServers),
            widths: Box::new(|_| {}),
            key_answers: Box::new(NoKeyAnswers),
            folder_answers: Box::new(NoKeyAnswers),
        };
        // A PNG's signature and the header of a 64×64 image.
        let mut picture = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        picture.extend_from_slice(&64_u32.to_be_bytes());
        picture.extend_from_slice(&64_u32.to_be_bytes());
        picture.extend_from_slice(&[8, 6, 0, 0, 0]);
        let question = wire::RemotePasteRequest {
            host_id: "elsewhere".into(),
            target: dure_phone_hub::session_file::PasteTarget {
                workspace_id: "workspace".into(),
                session_id: "session".into(),
                expected_terminal_epoch: "terminal".into(),
            },
            image: dure_hub_protocol::prompt_image::PromptImageHeader {
                media_type: "image/png".into(),
                bytes: picture.len() as u64,
            },
            within_ms: 5_000,
        };
        let (mut hub_end, screen_end) = dure_phone_hub::screen_link::test_link::pair();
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
    // Windows names an account's home itself, whatever HOME says.
    #[cfg(unix)]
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

    #[cfg(unix)]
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
            servers: Box::new(NoServers),
            widths: Box::new(|_| {}),
            key_answers: Box::new(NoKeyAnswers),
            folder_answers: Box::new(NoKeyAnswers),
        };
        let within = Duration::from_secs(1);
        let asked = Instant::now();
        let listed = screen.remote_rows("gate", within);
        let took = asked.elapsed();
        assert!(listed.is_err(), "{listed:?}");
        // Sooner, it was refused before it was asked.
        assert!((within..within * 8).contains(&took), "{took:?}: {listed:?}");

        use dure_hub_protocol::frame;
        use std::io::Write as _;
        let question = wire::RemoteAttachRequest {
            host_id: "gate".into(),
            writable: true,
            within_ms: 12_000,
        };
        // The server is trusted, but neither credential can be read. No
        // connection is needed and no part of the target may cross the link.
        let question = frame::encode(&question, wire::MAX_REQUEST_BYTES).unwrap();
        let original = screen.layout.get();
        for (auth, code) in [("password", "password"), ("key", "no_key_file")] {
            let mut changed = original.clone();
            let ssh = changed.remote_hosts[0].ssh.as_mut().unwrap();
            ssh.auth = auth.into();
            ssh.key_path = None;
            screen.layout.set(changed);
            let (mut backend, app) = dure_phone_hub::screen_link::test_link::pair();
            backend.write_all(&question).unwrap();
            screen.answer(wire::REMOTE_ATTACH, app);
            let bytes = frame::read_bytes(&mut backend, wire::MAX_REQUEST_BYTES).unwrap();
            assert_eq!(
                bytes,
                format!(r#"{{"type":"refused","detail":"","code":"{code}"}}"#).as_bytes()
            );
        }
        screen.layout.set(original);

        // A terminal that the hub no longer asks for, as its phone was removed, is
        // given up at once.
        let (mut hub_end, screen_end) = dure_phone_hub::screen_link::test_link::pair();
        hub_end.write_all(&question).unwrap();
        let asked = Instant::now();
        std::thread::scope(|scope| {
            let answers = scope.spawn(|| screen.answer(wire::REMOTE_ATTACH, screen_end));
            std::thread::sleep(Duration::from_millis(500));
            assert!(!answers.is_finished(), "it was refused before it was asked");
            drop(hub_end);
        });
        assert!(
            asked.elapsed() < Duration::from_secs(5),
            "{:?}",
            asked.elapsed()
        );
    }
}
