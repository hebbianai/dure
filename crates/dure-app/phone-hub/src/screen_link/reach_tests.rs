//! What the hub reaches through its screen: a phone's list and Attach of a
//! remote box, and the chats of another backend.

use super::*;
use crate::agent_chat::{BackendFailure, ChangeTeller, ChatBackend, ChatChanges, ChatHint};
use crate::host::remote_box_tests::{
    REMOTE_BOX, SILENT_BOX, ask_outcome, assert_ended, attach, failed, frame as framed,
    read_exactly, remote_account, rows_of, sessions_reaching,
};
use crate::host::{
    ChatAgents, LOCAL_PROFILE, ListedBox, ListedChats, RemoteBoxes as _, RemoteGateway,
};
use crate::layout::RemoteHost;
use crate::layout::{ChatAgent, LayoutState, SidebarLayout};
use crate::permission::{Asks, PhonePermission};
use crate::screen_link::chats::{self, ChatsByProfile};
use crate::screen_link::remote_boxes::{ScreenBoxes, answer_attach};
use crate::server::{CatalogSource as _, HubServices, LocalSessions};
use crate::terminal_width::tests::{ack, fence, hello, receipt, resize};
use crate::test_hub::{PhoneStream, TestHub};
use dure_app::AgentInputOriginV1;
use dure_hub_protocol::watch::{Change, Changes as _};

const PATIENCE: Duration = Duration::from_secs(10);

/// The desktop app: it reaches one remote box, and `chats` on every backend
/// that is not this computer's.
struct Desktop {
    /// The far end of each gateway it opened, as the box would hold it.
    boxes: Mutex<Sender<UnixStream>>,
    chats: Arc<Backend>,
    widths: Mutex<Sender<Snapshot>>,
    /// The time it was given to list each box.
    listed_within: Mutex<Sender<Duration>>,
}

struct Reached {
    boxes: Receiver<UnixStream>,
    chats: Arc<Backend>,
    widths: Receiver<Snapshot>,
    listed_within: Receiver<Duration>,
}

fn desktop() -> (Arc<Desktop>, Reached) {
    let (opened, boxes) = channel();
    let (told, widths) = channel();
    let (given, listed_within) = channel();
    let chats = Arc::new(Backend::default());
    let desktop = Desktop {
        boxes: Mutex::new(opened),
        chats: Arc::clone(&chats),
        widths: Mutex::new(told),
        listed_within: Mutex::new(given),
    };
    let reached = Reached {
        boxes,
        chats,
        widths,
        listed_within,
    };
    (Arc::new(desktop), reached)
}

impl Answers for Desktop {
    fn serves(&self) -> Vec<String> {
        [wire::REMOTE_ATTACH, wire::CHAT_REQUEST, wire::CHAT_WATCH]
            .map(String::from)
            .into()
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        match serves {
            wire::REMOTE_ATTACH => answer_attach(stream, |host_id, writable, within, _| {
                assert!(writable && within > Duration::from_secs(10), "{within:?}");
                if host_id != REMOTE_BOX {
                    return Err("no route to the box".to_string().into());
                }
                let (screen_end, box_end) = UnixStream::pair().unwrap();
                box_end.set_read_timeout(Some(PATIENCE)).unwrap();
                self.boxes.lock().unwrap().send(box_end).unwrap();
                Ok(RemoteGateway::over(screen_end, ()).unwrap())
            }),
            wire::CHAT_REQUEST => chats::answer_request(stream, self.chats.as_ref()),
            wire::CHAT_WATCH => chats::answer_watch(stream, self.chats.as_ref()),
            other => panic!("{other}"),
        }
    }

    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String> {
        let _ = self.listed_within.lock().unwrap().send(within);
        rows_of(host_id).map(|rows| ListedBox {
            rows,
            account: Some(remote_account()),
        })
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        let _ = self.widths.lock().unwrap().send(snapshot);
    }
}

fn sessions(hub: &Hub) -> LocalSessions {
    sessions_reaching(Arc::new(ScreenBoxes::new(Arc::clone(&hub.link))))
}

/// Hold each request at the app until the test answers it or drops the link.
struct Requests(Sender<UnixStream>);

impl Answers for Requests {
    fn serves(&self) -> Vec<String> {
        vec![wire::REMOTE_ATTACH.into()]
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        assert_eq!(serves, wire::REMOTE_ATTACH);
        self.0.send(stream).unwrap();
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        unreachable!()
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

fn serving(hub: &Hub) -> (TestHub, Attachment, Receiver<UnixStream>) {
    let (send, questions) = channel();
    let (screen, _) = hub.attach(Arc::new(Requests(send)));
    let phones = TestHub::start(|services| HubServices {
        source: Arc::new(sessions(hub)),
        ..services
    });
    (phones, screen, questions)
}

fn question(questions: &Receiver<UnixStream>) -> UnixStream {
    let mut stream = questions.recv_timeout(PATIENCE).unwrap();
    let request: Value = frame::read(&mut stream, wire::MAX_REQUEST_BYTES).unwrap();
    assert_eq!(request["host_id"], REMOTE_BOX);
    stream
}

/// A refusal from the same app must be readable while both ends are present.
fn password_refusal(phones: &TestHub, questions: &Receiver<UnixStream>) {
    let phone = ask_outcome(phones, REMOTE_BOX);
    let mut stream = question(questions);
    stream
        .write_all(&framed(
            br#"{"type":"refused","detail":"","code":"password"}"#,
        ))
        .unwrap();
    failed(phone, "password");
}

#[test]
fn remote_attach_carries_each_screen_code_to_the_phone_alone() {
    let hub = Hub::hosting();
    let (phones, _screen, questions) = serving(&hub);
    for code in [
        "verify",
        "capabilities",
        "start",
        "not_told",
        "password",
        "rsa_host_key",
        "rsa_login",
        "no_key_file",
        "key_locked",
        "key_unusable",
        "untrusted",
        "revoked",
        "route",
        "other_host_key",
        "login_refused",
        "unreachable",
        "other_host",
    ] {
        let phone = ask_outcome(&phones, REMOTE_BOX);
        let stream = questions.recv_timeout(PATIENCE).unwrap();
        answer_attach(stream, |_, _, _, _| {
            Err(crate::host::GatewayError {
                detail: "dev@private.test /private ssh error".into(),
                failure: Some(serde_json::from_value(json!(code)).unwrap()),
            })
        });
        failed(phone, code);
    }
}

#[test]
fn remote_attach_classifies_the_failed_ssh_step_before_sending_any_bytes() {
    use hmux_ssh_transport::{
        HostKeyPolicy, SshAuthentication as Auth, SshEndpoint, SshExecConfig,
        SshTransportError as Error,
    };
    let hub = Hub::hosting();
    let (phones, _screen, questions) = serving(&hub);
    let password = || Auth::Password("secret".into());
    let key = || Auth::PrivateKey {
        openssh_pem: "bad key".into(),
        passphrase: None,
    };
    let login = || Error::Authentication {
        user: "dev".into(),
        agent: None,
    };
    let target = || "private.test:22".to_string();
    let detail = || "private details".to_string();
    let automatic = |keys| Auth::Automatic { agent: false, keys };
    let locked = || "-----BEGIN ENCRYPTED PRIVATE KEY-----".to_string();
    let damaged = || "damaged".to_string();
    for (auth, error, code) in [
        (
            password(),
            Error::Connect {
                target: target(),
                detail: detail(),
            },
            "unreachable",
        ),
        (
            password(),
            Error::HostKeyRejected {
                target: target(),
                fingerprint: "private".into(),
                advice: None,
            },
            "other_host_key",
        ),
        (password(), login(), "password"),
        (key(), login(), "login_refused"),
        (
            Auth::Automatic {
                agent: false,
                keys: vec![],
            },
            login(),
            "no_key_file",
        ),
        (
            key(),
            Error::PrivateKey { detail: detail() },
            "key_unusable",
        ),
        (
            Auth::PrivateKey {
                openssh_pem: locked(),
                passphrase: None,
            },
            Error::PrivateKey { detail: detail() },
            "key_locked",
        ),
        (
            automatic(vec![damaged()]),
            Error::PrivateKey { detail: detail() },
            "key_unusable",
        ),
        (
            automatic(vec![locked()]),
            Error::PrivateKey { detail: detail() },
            "key_locked",
        ),
        (
            automatic(vec![damaged(), locked()]),
            Error::PrivateKey { detail: detail() },
            "key_locked",
        ),
        (
            automatic(vec![locked(), "usable".into()]),
            login(),
            "login_refused",
        ),
        (
            key(),
            Error::Exec {
                command: "/private/hmux".into(),
                detail: "backend too old".into(),
            },
            "other_host",
        ),
    ] {
        let phone = ask_outcome(&phones, REMOTE_BOX);
        let stream = questions.recv_timeout(PATIENCE).unwrap();
        answer_attach(stream, |_, _, _, _| {
            let config = SshExecConfig::new(
                SshEndpoint {
                    host: "private.test".into(),
                    port: 22,
                },
                "dev",
                auth,
                HostKeyPolicy::pinned(["private".into()]),
            );
            RemoteGateway::open_ssh(config, |_| Err(error)).map_err(Into::into)
        });
        failed(phone, code);
    }
}

#[test]
fn remote_attach_reports_only_the_screens_known_code_in_the_backend_log() {
    use crate::trouble::{HubTrouble, TerminalStep, take_reported};

    let hub = Hub::hosting();
    let (send, questions) = channel();
    let (_screen, _) = hub.attach(Arc::new(Requests(send)));
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link));
    let host = sessions(&hub).layout.remote_host(REMOTE_BOX).unwrap();
    for (suffix, reason) in [
        ("", None),
        (r#","code":"future""#, None),
        (r#","code":"key_locked""#, Some("key_locked")),
    ] {
        let reply = format!(r#"{{"type":"refused","detail":"private"{suffix}}}"#);
        std::thread::scope(|scope| {
            let refusal = scope.spawn(|| {
                assert!(
                    boxes
                        .gateway(&host, true, &PhonePermission::always())
                        .is_err()
                );
                take_reported()
            });
            question(&questions)
                .write_all(&framed(reply.as_bytes()))
                .unwrap();
            let expected = HubTrouble::Terminal(TerminalStep::OtherHost(reason));
            assert_eq!(refusal.join().unwrap(), [(expected, None)]);
        });
    }
}

#[test]
fn remote_attach_an_older_screen_or_an_unknown_code_gives_no_reason() {
    let hub = Hub::hosting();
    let (phones, _screen, questions) = serving(&hub);
    for suffix in [
        "",
        r#","code":"future""#,
        r#","code":{"kind":"password"}"#,
        r#","code":{"password":null}"#,
        r#","code":null"#,
    ] {
        let mut phone = ask_outcome(&phones, REMOTE_BOX);
        let mut stream = question(&questions);
        let old = format!(
            r#"{{"type":"refused","detail":"password dev@private.test /private"{suffix}}}"#
        );
        stream.write_all(&framed(old.as_bytes())).unwrap();
        assert_ended(&mut phone);
    }
    password_refusal(&phones, &questions);
    // A phone that never asked for a result gets no bytes even for a known code.
    let mut phone = phones.ask(dure_hub_protocol::hello::HubRequest::Attach {
        writable: false,
        box_id: REMOTE_BOX.into(),
        attach_outcome: false,
    });
    answer_attach(questions.recv_timeout(PATIENCE).unwrap(), |_, _, _, _| {
        Err(crate::own_boxes::Unreached::Password.into())
    });
    assert_ended(&mut phone);
}

#[test]
fn remote_attach_losing_the_screen_or_the_phone_during_open_is_silent() {
    for remove in [true, false] {
        let hub = Hub::hosting();
        let (phones, screen, questions) = serving(&hub);
        password_refusal(&phones, &questions);
        let mut phone = ask_outcome(&phones, REMOTE_BOX);
        let mut stream = question(&questions);
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        if remove {
            phones.remove_phone_now();
            let _ = stream.write_all(&framed(
                br#"{"type":"refused","detail":"","code":"password"}"#,
            ));
        } else {
            drop(screen);
        }
        assert_ended(&mut phone);
        assert_ended(&mut stream);
        assert!(questions.try_recv().is_err());
    }

    let hub = Hub::hosting();
    let (phones, _screen, questions) = serving(&hub);
    let mut phone = ask_outcome(&phones, REMOTE_BOX);
    let stream = questions.recv_timeout(PATIENCE).unwrap();
    answer_attach(stream, |_, _, _, _| {
        // Keep the socket open so a leaked reply would be visible.
        phones.connections().let_go_of_all();
        Err(crate::own_boxes::Unreached::OtherHostKey.into())
    });
    assert_ended(&mut phone);
    phones.connections().permit_nothing(true);
    assert_ended(&mut ask_outcome(&phones, REMOTE_BOX));
    assert!(questions.try_recv().is_err());
}

#[test]
fn remote_attach_after_open_a_version_refusal_and_network_loss_stay_hmux() {
    let hub = Hub::hosting();
    // The same link takes a setup failure before a terminal opens.
    let (phones, screen, questions) = serving(&hub);
    password_refusal(&phones, &questions);
    drop(screen);
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let opened = framed(br#"{"kind":"opened"}"#);
    use hmux_session_protocol::{ErrorCode, ErrorFrame, FrameBody, RetryPosture};
    let refusal = crate::terminal_width::tests::control(FrameBody::Error(ErrorFrame {
        code: ErrorCode::UnsupportedProtocolVersion,
        origin_code: None,
        message: "older backend".into(),
        retry: RetryPosture::Never,
        required_capability: None,
        supported_versions: None,
        in_reply_to_request_id: None,
    }));
    for answer in [refusal, ack(fence(), true)] {
        let mut phone = ask_outcome(&phones, REMOTE_BOX);
        let mut server = reached.boxes.recv_timeout(PATIENCE).unwrap();
        assert_eq!(read_exactly(&mut phone, opened.len()), opened);
        let greeting = hello();
        phone.write_all(&greeting).unwrap();
        phone.flush().unwrap();
        assert_eq!(read_exactly(&mut server, greeting.len()), greeting);
        server.write_all(&answer).unwrap();
        assert_eq!(read_exactly(&mut phone, answer.len()), answer);
        drop(server);
        assert_ended(&mut phone);
        assert!(reached.boxes.try_recv().is_err());
    }
}

#[test]
fn remote_attach_an_older_backend_reads_the_refusal_without_private_details() {
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum OldAnswer {
        Opened,
        Refused { detail: String },
    }
    use dure_hub_protocol::attach::Failure;
    for (failure, suffix) in [
        (None, ""),
        (Some(Failure::Password), r#","code":"password""#),
    ] {
        let (mut backend, app) = UnixStream::pair().unwrap();
        backend
            .write_all(&framed(
                br#"{"host_id":"gate","writable":true,"within_ms":1000}"#,
            ))
            .unwrap();
        answer_attach(app, |_, _, _, _| {
            Err(crate::host::GatewayError {
                detail: "dev@private.test /private ssh error".into(),
                failure,
            })
        });
        let mut bytes = Vec::new();
        backend.read_to_end(&mut bytes).unwrap();
        assert_eq!(
            bytes,
            framed(format!(r#"{{"type":"refused","detail":""{suffix}}}"#).as_bytes())
        );
        let answer: OldAnswer =
            frame::read(&mut bytes.as_slice(), wire::MAX_REQUEST_BYTES).unwrap();
        assert!(matches!(answer, OldAnswer::Refused { detail } if detail.is_empty()));
    }
}

/// Why each remote box was not listed, by its id.
fn unreachable(sessions: &LocalSessions) -> Vec<(String, String)> {
    let catalog = sessions.catalog();
    assert!(catalog.sessions.is_empty(), "{:?}", catalog.sessions);
    let unreachable = catalog.unreachable.into_iter();
    unreachable.map(|it| (it.box_id, it.detail)).collect()
}

fn each_box(detail: &str) -> Vec<(String, String)> {
    [REMOTE_BOX, SILENT_BOX]
        .map(|host_id| (host_id.to_string(), detail.to_string()))
        .into()
}

const NO_SCREEN: &str = "This computer's hub reaches remote servers only while Dure is open";
const NO_ANSWER: &str = "Dure did not answer for this server";

#[test]
fn a_remote_box_is_listed_through_the_screen() {
    let hub = Hub::hosting();
    let sessions = sessions(&hub);
    let (desktop, _reached) = desktop();
    let (screen, _) = hub.attach(desktop);

    let catalog = sessions.catalog();
    let rows: Vec<_> = catalog
        .sessions
        .iter()
        .map(|row| (row.session_id.as_str(), row.display_title.as_deref()))
        .collect();
    assert_eq!(rows, [("seated", Some("Seated")), ("unseated", None)]);
    assert_eq!(catalog.unreachable.len(), 1);
    assert_eq!(catalog.unreachable[0].box_id, SILENT_BOX);
    assert_eq!(catalog.unreachable[0].detail, "no route to the box");
    // The account the screen read the box as crosses with its rows (#2247).
    assert_eq!(
        catalog.boxes,
        [
            crate::catalog::HubBox::checked(REMOTE_BOX.into(), remote_account())
                .unwrap()
                .with_label("Gate")
        ]
    );

    drop(screen);
    until("the screen left", || !hub.link.attached());
    let asked = Instant::now();
    assert_eq!(unreachable(&sessions), each_box(NO_SCREEN));
    assert!(asked.elapsed() < SOON, "{:?}", asked.elapsed());
}

fn until_asked_for_rows(control: &mut UnixStream) {
    while !matches!(
        frame::read(control, wire::MAX_CONTROL_BYTES).unwrap(),
        wire::ToScreen::RemoteRowsAsk { .. }
    ) {}
}

/// A list waits for a screen that never answers no longer than it may, and not
/// at all for one that leaves.
#[test]
fn a_remote_box_is_unreachable_in_time_when_the_screen_is_silent_or_leaves() {
    let hub = Hub::hosting();
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link));
    let host = sessions(&hub).layout.remote_host(REMOTE_BOX).unwrap();
    let (mut control, _) = hub.control("stable", "g-1");
    let asked = Instant::now();
    let listed = boxes.catalog(&host, Duration::from_millis(400));
    assert_eq!(listed, Err(NO_ANSWER.to_string()));
    assert!((Duration::from_millis(400)..PATIENCE).contains(&asked.elapsed()));
    until_asked_for_rows(&mut control);

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| boxes.catalog(&host, PATIENCE));
        until_asked_for_rows(&mut control);
        let left = Instant::now();
        drop(control);
        assert_eq!(waiting.join().unwrap(), Err(NO_ANSWER.to_string()));
        assert!(left.elapsed() < PATIENCE / 2, "{:?}", left.elapsed());
    });
}

/// This backend's chat agents, read in no less than the given time.
struct SlowChats(Duration);

impl ChatAgents for SlowChats {
    fn list(&self, _: &SidebarLayout, _: Duration) -> ListedChats {
        std::thread::sleep(self.0);
        ListedChats::default()
    }

    fn find(&self, _: &str, _: Duration) -> Result<Option<ChatAgent>, String> {
        unreachable!("a list finds no agent")
    }
}

/// The hub has 16 s for a whole list. A remote box gets 15 s of it at most, and
/// no more than reading the chat agents left. The screen is told its time, less
/// what the hub needs to pass the answer on.
#[test]
fn a_remote_box_is_given_what_the_list_has_left() {
    const WHOLE_LIST: Duration = Duration::from_secs(16);
    const ONE_BOX: Duration = Duration::from_secs(15);
    let hub = Hub::hosting();
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let slow = Duration::from_secs(3);
    for (chats_take, at_most) in [(Duration::ZERO, ONE_BOX), (slow, WHOLE_LIST - slow)] {
        let mut sessions = sessions(&hub);
        sessions.chats = Arc::new(SlowChats(chats_take));
        sessions.catalog();
        for _ in [REMOTE_BOX, SILENT_BOX] {
            let within = reached.listed_within.recv_timeout(SOON).unwrap();
            let given = at_most - Duration::from_secs(2)..at_most;
            assert!(given.contains(&within), "{within:?} of {at_most:?}");
        }
    }
}

/// A phone attached to the remote box through the screen, and the box's end.
fn attached(hub: &Hub, reached: &Reached) -> (TestHub, PhoneStream, UnixStream) {
    let (phone_hub, phone) = attach(sessions(hub), Arc::clone(&hub.widths));
    let box_end = reached.boxes.recv_timeout(PATIENCE).expect("a gateway");
    (phone_hub, phone, box_end)
}

/// The phone's terminal width of a remote box reaches the desktop, which shows
/// that terminal at it.
#[test]
fn a_remote_attach_carries_frames_both_ways_and_its_width_reaches_the_screen() {
    let hub = Hub::hosting();
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let (_phone_hub, mut phone, mut box_end) = attached(&hub, &reached);

    let mut exchange = |upstream: Vec<u8>, downstream: Vec<u8>| {
        phone.write_all(&upstream).unwrap();
        phone.flush().unwrap();
        assert_eq!(read_exactly(&mut box_end, upstream.len()), upstream);
        box_end.write_all(&downstream).unwrap();
        assert_eq!(read_exactly(&mut phone, downstream.len()), downstream);
    };
    exchange(hello(), ack(fence(), true));
    exchange(resize(1, 1, 53), receipt(1, true));
    let told = std::iter::from_fn(|| reached.widths.recv_timeout(SOON).ok())
        .find(|snapshot| !snapshot.observations.is_empty())
        .expect("the width");
    assert_eq!(told.observations[0].route, Route::remote(REMOTE_BOX.into()));
    assert_eq!(told.observations[0].columns, 53);

    // Frames the hub cannot read pass too, whatever their size. They only end
    // its observation.
    exchange(framed(&[7; 40]), framed(&[8; 300_000]));
}

/// Whoever ends it, nobody is left waiting: not the phone, and not a gateway
/// on the box. The box is quiet in each, so no output is there to notice by.
#[test]
fn a_remote_attach_ends_on_both_sides_whoever_ends_it() {
    type End = fn(&Hub, Attachment, &PhoneStream) -> Option<Attachment>;
    let ends: [(&str, End); 4] = [
        ("the phone's connection closes", |_, screen, phone| {
            phone.sock.shutdown(std::net::Shutdown::Both).unwrap();
            Some(screen)
        }),
        ("the screen detaches", |_, screen, _| {
            drop(screen);
            None
        }),
        ("the hub closes", |hub, screen, _| {
            hub.link.close();
            Some(screen)
        }),
        ("the relay link stops", |hub, screen, _| {
            drop(hub.link.hold());
            Some(screen)
        }),
    ];
    for (name, end) in ends {
        let hub = Hub::hosting();
        let (desktop, reached) = desktop();
        let (screen, _) = hub.attach(desktop);
        let (_phone_hub, mut phone, mut box_end) = attached(&hub, &reached);
        let ended = Instant::now();
        let _screen = end(&hub, screen, &phone);
        assert_ended(&mut phone);
        assert_ended(&mut box_end);
        assert!(ended.elapsed() < SOON, "{name}: {:?}", ended.elapsed());
    }
}

#[test]
fn a_box_the_screen_cannot_open_or_without_a_screen_is_refused_with_the_reason() {
    let hub = Hub::hosting();
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link));
    let layout = sessions(&hub).layout;
    let refusal = |host_id: &str| {
        let host = layout.remote_host(host_id).unwrap();
        boxes
            .gateway(&host, true, &PhonePermission::always())
            .err()
            .expect("refused")
            .detail
    };
    assert_eq!(refusal(REMOTE_BOX), NO_SCREEN);
    let (desktop, _reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    assert_eq!(refusal(SILENT_BOX), "", "the app sends no diagnostic");
}

/// A backend that keeps what it was asked.
#[derive(Default)]
struct Backend {
    asked: Mutex<Vec<String>>,
    /// The hint each request came with.
    hints: Mutex<Vec<Option<ChatHint>>>,
    /// The watches it serves. Each is dropped with its subscription.
    watches: Mutex<Vec<ChangeTeller>>,
    subscribed: Arc<()>,
}

impl ChatBackend for Backend {
    fn request(
        &self,
        profile_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        hint: Option<ChatHint>,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        assert!(within <= PATIENCE);
        if operation == "slow" {
            // As one that waits for its backend, and asks again before it goes there.
            self.asked.lock().unwrap().push("slow".into());
            let until = Instant::now() + PATIENCE;
            while asks.may_go_on() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if !asks.may_go_on() {
            self.asked.lock().unwrap().push("given up".into());
            return Err(BackendFailure::deadline_exceeded());
        }
        self.hints.lock().unwrap().push(hint);
        let mut asked = self.asked.lock().unwrap();
        asked.push(format!("{profile_id} {operation}"));
        if operation == "refused" {
            return Err(BackendFailure {
                code: "agent_conversation_not_found".into(),
                message: "no such agent".into(),
            });
        }
        Ok(body)
    }

    fn subscribe(&self, _: &str, _: Value, _: Duration) -> Result<ChatChanges, BackendFailure> {
        Ok(ChatChanges::told(|tell| {
            self.watches.lock().unwrap().push(tell);
            Arc::clone(&self.subscribed)
        }))
    }
}

impl Backend {
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    fn change(&self) {
        for watch in self.watches.lock().unwrap().iter() {
            watch.changed();
        }
    }

    fn watched(&self) -> usize {
        Arc::strong_count(&self.subscribed) - 1
    }
}

fn agent(agent_id: &str, profile_id: &str) -> ChatAgent {
    ChatAgent {
        runs_on: None,
        agent_id: agent_id.into(),
        backend_profile_id: profile_id.into(),
        provider_id: "claude".into(),
        name: None,
        rest: None,
        ended: false,
    }
}

impl ChatAgents for Backend {
    fn list(&self, _: &SidebarLayout, _: Duration) -> ListedChats {
        ListedChats {
            agents: vec![agent("here", LOCAL_PROFILE)],
            unread: None,
        }
    }

    fn find(&self, agent_id: &str, _: Duration) -> Result<Option<ChatAgent>, String> {
        Ok((agent_id == "here").then(|| agent("here", LOCAL_PROFILE)))
    }
}

/// This computer's backend, and the chats of a hub whose screen shows one agent
/// of it and one on the backend `remote`.
fn chats(hub: &Hub) -> (Arc<Backend>, ChatsByProfile<Backend>, SidebarLayout) {
    let seat = |order: u32| json!({ "desktop": "Workspace", "project": "dure", "title": "Chat", "order": order });
    let placements = json!({ "here": seat(0), "there": seat(1) });
    let shown = SidebarLayout {
        placements: serde_json::from_value(placements).unwrap(),
        desktop_order: vec!["Workspace".into()],
        chat_agents: vec![agent("here", LOCAL_PROFILE), agent("there", "remote")],
        ..Default::default()
    };
    let layout = Arc::new(LayoutState::default());
    layout.set(shown.clone());
    let own = Arc::new(Backend::default());
    let chats = ChatsByProfile::new(Arc::clone(&own), Arc::clone(&hub.link), layout);
    (own, chats, shown)
}

#[test]
fn an_agent_on_another_backend_is_listed_only_while_a_screen_is_attached() {
    let hub = Hub::hosting();
    let (_own, chats, shown) = chats(&hub);
    let listed = || -> Vec<(String, String)> {
        let listed = chats.list(&shown, PATIENCE).agents.into_iter();
        listed
            .map(|agent| (agent.agent_id, agent.backend_profile_id))
            .collect()
    };
    let here = ("here".to_string(), LOCAL_PROFILE.to_string());
    let there = ("there".to_string(), "remote".to_string());
    // Found also without a screen: the request to it then says why it fails.
    let found = || {
        let found = |agent_id| chats.find(agent_id, PATIENCE).unwrap().is_some();
        found("here") && found("there") && !found("nowhere")
    };

    assert_eq!(listed(), std::slice::from_ref(&here));
    assert!(found());

    let (desktop, _reached) = desktop();
    let (screen, _) = hub.attach(desktop);
    // This computer's own is listed once, by this backend.
    assert_eq!(listed(), [here.clone(), there]);
    assert!(found());

    drop(screen);
    until("the screen left", || !hub.link.attached());
    assert_eq!(listed(), [here]);
    assert!(found());
}

#[test]
fn conversation_reads_reach_the_local_backend_without_a_screen() {
    let hub = Hub::hosting();
    let (own, chats, _) = chats(&hub);
    let read = |profile| {
        chats.request(
            profile,
            "agent_conversation.read",
            json!({}),
            PATIENCE,
            None,
            Asks::Reads,
        )
    };
    assert!(read(LOCAL_PROFILE).is_ok());
    assert_eq!(
        own.asked(),
        [format!("{LOCAL_PROFILE} agent_conversation.read")]
    );
    assert_eq!(read("remote"), Err(BackendFailure::screen_unreachable()));
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    assert!(read("remote").is_ok());
    assert_eq!(reached.chats.asked(), ["remote agent_conversation.read"]);
}

#[test]
fn a_request_goes_to_the_backend_the_agent_is_on() {
    let hub = Hub::hosting();
    let (own, chats, _) = chats(&hub);
    let (desktop, reached) = desktop();
    let send = |profile_id: &str, operation: &str| {
        chats.request(
            profile_id,
            operation,
            json!({ "text": "hi" }),
            PATIENCE,
            None,
            Asks::Reads,
        )
    };

    // Nobody was asked, so the phone may send it again.
    let refused = send("remote", "send").unwrap_err();
    assert_eq!(refused, BackendFailure::screen_unreachable());

    let (_screen, _) = hub.attach(desktop);
    assert_eq!(send("remote", "send"), Ok(json!({ "text": "hi" })));
    assert_eq!(
        send("remote", "refused").unwrap_err().code,
        "agent_conversation_not_found"
    );
    assert_eq!(reached.chats.asked(), ["remote send", "remote refused"]);
    assert!(own.asked().is_empty());

    assert_eq!(send(LOCAL_PROFILE, "send"), Ok(json!({ "text": "hi" })));
    assert_eq!(own.asked(), ["local send"]);
    assert!(reached.chats.asked().is_empty());
}

/// The person's mark on a phone's message crosses the screen with its chat
/// request and reaches the screen's backend as the hub gave it. A watch
/// carries none, and this computer's own backend is asked in process
/// (#2239).
#[test]
fn a_phones_mark_crosses_the_screen_only_with_its_chat_request() {
    let hub = Hub::hosting();
    let (own, chats, _) = chats(&hub);
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let person = Some(ChatHint::Input(AgentInputOriginV1::Person));
    for origin in [person, None] {
        chats
            .request("remote", "send", json!({}), PATIENCE, origin, Asks::Reads)
            .unwrap();
    }
    let _watch = chats.subscribe("remote", json!({}), PATIENCE).unwrap();
    assert_eq!(*reached.chats.hints.lock().unwrap(), [person, None]);
    assert_eq!(reached.chats.asked(), ["remote send", "remote send"]);
    assert_eq!(reached.chats.watched(), 1);

    chats
        .request(
            LOCAL_PROFILE,
            "send",
            json!({}),
            PATIENCE,
            person,
            Asks::Reads,
        )
        .unwrap();
    assert_eq!(*own.hints.lock().unwrap(), [person]);
}

#[test]
fn a_phone_can_request_selection_over_the_screen_even_with_an_older_backend() {
    let hub = Hub::hosting();
    let (_, chats, _) = chats(&hub);
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let read = "agent_conversation.read";
    let body = json!({"limit": 128});
    let answer = chats.request(
        "remote",
        read,
        body.clone(),
        PATIENCE,
        Some(ChatHint::Selection),
        Asks::Reads,
    );
    assert_eq!(answer, Ok(body));
    let hint = reached.chats.hints.lock().unwrap()[0].unwrap();
    let capability = "agent_conversation.read.selection.v1";
    assert_eq!(
        hint.selection_capability(read, &["agent_conversation.read.v10".into()]),
        None
    );
    assert_eq!(
        hint.selection_capability(read, &[capability.into()]),
        Some(capability)
    );
    assert_eq!(
        hint.selection_capability("agent_conversation.subscribe", &[capability.into()]),
        None
    );
}

/// The screen took the request and left: it may have acted on it, so the phone
/// must not be told that nothing was done.
#[test]
fn a_request_the_screen_took_and_lost_is_not_called_undone() {
    let hub = Hub::hosting();
    let (_own, chats, _) = chats(&hub);
    let (mut control, _) = hub.control_serving("stable", "g-1", wire::CHAT_REQUEST);
    std::thread::scope(|scope| {
        let sent = scope
            .spawn(|| chats.request("remote", "send", Value::Null, PATIENCE, None, Asks::Reads));
        let stream_id = loop {
            match frame::read(&mut control, wire::MAX_CONTROL_BYTES).unwrap() {
                wire::ToScreen::Open { stream_id, .. } => break stream_id,
                _ => continue,
            }
        };
        let mut stream = UnixStream::connect(&hub.path).unwrap();
        let hello = wire::encode_hello(Stream::Request {
            attach_id: "attach-1".into(),
            stream_id,
        });
        stream.write_all(&hello.unwrap()).unwrap();
        let taken: wire::ChatRequest = frame::read(&mut stream, wire::MAX_REQUEST_BYTES).unwrap();
        assert_eq!(taken.operation, "send");
        drop(stream);
        assert_eq!(
            sent.join().unwrap(),
            Err(BackendFailure::deadline_exceeded())
        );
    });
}

#[test]
fn a_watch_tells_each_change_until_either_side_ends_it() {
    let hub = Hub::hosting();
    let (_own, chats, _) = chats(&hub);
    let (desktop, reached) = desktop();
    let (screen, _) = hub.attach(desktop);
    let watch = || chats.subscribe("remote", json!({}), PATIENCE).unwrap();

    let first = watch();
    reached.chats.change();
    assert_eq!(first.next(SOON), Change::Changed);
    assert_eq!(first.next(Duration::from_millis(50)), Change::Silent);
    drop(first);
    // Noticed at the next change at the latest.
    until("the phone's watch is let go", || {
        reached.chats.change();
        reached.chats.watched() == 0
    });

    let second = watch();
    drop(screen);
    assert_eq!(second.next(SOON), Change::Ended);
}

/// No change comes to notice by, so the screen looks.
#[test]
fn a_quiet_watch_is_let_go_when_the_hub_leaves() {
    let (hub_end, mut screen_end) = UnixStream::pair().unwrap();
    let backend = Backend::default();
    let changes = backend.subscribe("remote", json!({}), PATIENCE).unwrap();
    std::thread::scope(|scope| {
        let quiet = Duration::from_millis(50);
        let following =
            scope.spawn(move || chats::follow(&changes, quiet, &mut screen_end, b"changed"));
        std::thread::sleep(quiet * 4);
        assert!(!following.is_finished(), "a quiet watch stays open");
        drop(hub_end);
        until("it is let go", || following.is_finished());
    });
    assert_eq!(backend.watched(), 0);
}

/// A desktop that answers only pastes: it records each one, as the box it
/// reaches would be handed it, and says where the box saved it.
#[derive(Default)]
struct PastingDesktop {
    pasted: Mutex<Vec<(String, crate::session_file::PasteTarget, Vec<u8>)>>,
}

impl Answers for PastingDesktop {
    fn serves(&self) -> Vec<String> {
        vec![wire::REMOTE_PASTE.to_string()]
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        assert_eq!(serves, wire::REMOTE_PASTE);
        crate::screen_link::remote_boxes::answer_paste(
            stream,
            |host_id, target, image, picture, within, _| {
                assert_eq!(image.bytes, picture.len() as u64);
                assert!(within > Duration::from_secs(10), "{within:?}");
                self.pasted.lock().unwrap().push((
                    host_id.to_string(),
                    target.clone(),
                    picture.to_vec(),
                ));
                dure_hub_protocol::session_file::SessionFileResult::Saved {
                    path: "/tmp/hmux-paste.1/0-pasted-image.png".into(),
                }
            },
        );
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        Err("not asked here".into())
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

fn pasted_target() -> crate::session_file::PasteTarget {
    crate::session_file::PasteTarget {
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        expected_terminal_epoch: "attached-terminal".into(),
    }
}

fn pasted_into(
    boxes: &ScreenBoxes,
    picture: &[u8],
) -> dure_hub_protocol::session_file::SessionFileResult {
    let host = crate::layout::RemoteHost {
        id: REMOTE_BOX.into(),
        name: "Gate".into(),
        ssh: None,
    };
    let image = dure_hub_protocol::prompt_image::PromptImageHeader {
        media_type: "image/png".into(),
        bytes: picture.len() as u64,
    };
    boxes.paste(
        &host,
        &pasted_target(),
        &image,
        picture,
        std::time::Instant::now() + crate::roundtrip::ROUND_TRIP_DEADLINE,
        &crate::permission::PhonePermission::always(),
    )
}

/// The backend's hub hands a remote box's paste to the screen, picture and
/// all, and answers with what the screen's box said; its rows offer pastes
/// only while the screen takes them. A phone's paste crosses the whole way.
#[test]
fn a_remote_box_is_pasted_into_through_the_screen() {
    use dure_hub_protocol::prompt_image::{PromptImageHeader, write_image};
    use dure_hub_protocol::session_file::{MAX_RESULT_BYTES, SessionFileResult};
    let hub = Hub::hosting();
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link));
    assert!(!boxes.takes_pastes());
    let desktop = Arc::new(PastingDesktop::default());
    let (_screen, _) = hub.attach(Arc::clone(&desktop) as Arc<dyn Answers>);
    assert!(boxes.takes_pastes());
    let picture = dure_hub_protocol::prompt_image::test_pictures::png(640, 480);
    let saved = SessionFileResult::Saved {
        path: "/tmp/hmux-paste.1/0-pasted-image.png".into(),
    };
    assert_eq!(pasted_into(&boxes, &picture), saved);

    let sessions = sessions(&hub);
    let phone_hub = TestHub::start(|services| {
        crate::server::HubServices {
            source: Arc::new(sessions),
            ..services
        }
        .saving_pastes_with(
            Arc::new(crate::session_file::LocalPastes::new(Arc::new(
                crate::host::remote_box_tests::NoSessions,
            ))),
            Arc::default(),
        )
    });
    let mut phone = phone_hub.ask(dure_hub_protocol::hello::HubRequest::StageSessionFileV2 {
        box_id: REMOTE_BOX.into(),
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        expected_terminal_epoch: "attached-terminal".into(),
        image: PromptImageHeader {
            media_type: "image/png".into(),
            bytes: picture.len() as u64,
        },
    });
    write_image(&mut phone, &picture).unwrap();
    let answered: SessionFileResult =
        dure_hub_protocol::frame::read(&mut phone, MAX_RESULT_BYTES).unwrap();
    assert_eq!(answered, saved);
    let pasted = desktop.pasted.lock().unwrap();
    let once = (REMOTE_BOX.to_string(), pasted_target(), picture);
    assert_eq!(*pasted, [once.clone(), once]);
}

/// A screen whose Dure predates pastes on a server is never asked one: the
/// paste is refused with what to do.
#[test]
fn a_screen_that_does_not_paste_is_not_asked_to() {
    let hub = Hub::hosting();
    let (desktop, _reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link)).on("Laptop");
    assert!(!boxes.takes_pastes());
    let picture = dure_hub_protocol::prompt_image::test_pictures::png(64, 64);
    assert_eq!(
        pasted_into(&boxes, &picture),
        dure_hub_protocol::session_file::SessionFileResult::refused(
            "Update Dure on Laptop to paste into this server's terminal, then paste again"
        )
    );
}

/// With no screen at all, the phone is told to open Dure on the computer.
#[test]
fn with_no_screen_a_servers_paste_asks_for_dure_open() {
    let hub = Hub::hosting();
    let boxes = ScreenBoxes::new(Arc::clone(&hub.link)).on("Laptop");
    let picture = dure_hub_protocol::prompt_image::test_pictures::png(64, 64);
    assert_eq!(
        pasted_into(&boxes, &picture),
        dure_hub_protocol::session_file::SessionFileResult::refused(
            "Open Dure on Laptop to paste into this server's terminal, then paste again"
        )
    );
}

/// The way to each box as the hub knows it now, and the boxes it was asked to
/// reach itself.
#[derive(Default)]
struct OwnWay {
    port: Mutex<Option<u16>>,
    asked: Mutex<Vec<(String, Option<u16>)>>,
    fails: std::sync::atomic::AtomicBool,
}

impl crate::own_boxes::KnownBoxes for OwnWay {
    fn access(&self, box_id: &str) -> Option<crate::box_access::BoxAccess> {
        let port = (*self.port.lock().unwrap())?;
        Some(crate::box_access::BoxAccess {
            id: box_id.to_string(),
            login: crate::box_access::BoxLogin::Auto(crate::box_access::BoxAddress {
                host: "build.test".into(),
                port,
                user: "dev".into(),
                key_path: None,
                ssh_config_alias: None,
                known_hosts_name: None,
                route_digest: None,
            }),
        })
    }
}

impl crate::host::RemoteBoxes for OwnWay {
    fn catalog(&self, host: &RemoteHost, _within: Duration) -> Result<ListedBox, String> {
        let port = host.ssh.as_ref().map(|ssh| ssh.port);
        self.asked.lock().unwrap().push((host.id.clone(), port));
        if self.fails.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("it is gone".into());
        }
        rows_of(REMOTE_BOX).map(ListedBox::from)
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        _writable: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        Err(format!("the hub's own way to {}", host.id).into())
    }
}

/// With a screen, the screen answers for a box. Without one the hub reaches it
/// itself, by what it knows of the box at that moment.
#[test]
fn the_hub_reaches_a_box_itself_only_without_a_screen() {
    use crate::host::RemoteBoxes as _;
    let hub = Hub::hosting();
    let way = Arc::new(OwnWay::default());
    let boxes = crate::screen_link::remote_boxes::HubBoxes::reaching(
        ScreenBoxes::new(Arc::clone(&hub.link)),
        Arc::clone(&way) as _,
        Arc::clone(&way) as _,
        Arc::default(),
    );
    let host = RemoteHost {
        id: REMOTE_BOX.into(),
        name: "Build box".into(),
        ssh: None,
    };
    let listed = || {
        boxes
            .catalog(&host, Duration::from_secs(5))
            .map(|it| it.rows.len())
    };
    let asked = || std::mem::take(&mut *way.asked.lock().unwrap());
    let at = |port| (REMOTE_BOX.to_string(), port);

    *way.port.lock().unwrap() = Some(22);
    assert!(listed().is_ok());
    assert_eq!(asked(), [at(Some(22))]);
    // A box that moved is asked anew, never read from where it was.
    *way.port.lock().unwrap() = Some(2222);
    assert!(listed().is_ok());
    assert_eq!(asked(), [at(Some(2222))]);
    let own = boxes
        .gateway(&host, false, &PhonePermission::always())
        .err()
        .unwrap();
    assert_eq!(own.detail, format!("the hub's own way to {REMOTE_BOX}"));

    let (desktop, _reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    assert!(listed().is_ok());
    assert_eq!(asked(), [], "the screen answered");
}

/// A box that answers only once it is let go, and a terminal there that ends only
/// by its interrupt.
struct Asleep {
    wakes: Mutex<std::sync::mpsc::Receiver<()>>,
    asked: std::sync::mpsc::Sender<()>,
    opens: std::sync::atomic::AtomicBool,
}

struct Ends(std::sync::mpsc::Sender<()>);

impl hmux_client::transport::TransportInterrupt for Ends {
    fn interrupt(&self) {
        let _ = self.0.send(());
    }
}

impl crate::host::RemoteBoxes for Asleep {
    fn catalog(&self, _host: &RemoteHost, _within: Duration) -> Result<ListedBox, String> {
        let _ = self.asked.send(());
        let _ = self.wakes.lock().unwrap().recv();
        Err("it woke".into())
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        _writable: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        if self.opens.load(std::sync::atomic::Ordering::Relaxed) {
            let (ours, _theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let open = RemoteGateway::over(ours, ()).unwrap();
            let interrupt = Arc::new(Ends(self.asked.clone()));
            return Ok(RemoteGateway { interrupt, ..open });
        }
        self.catalog(host, Duration::ZERO)
            .map(|_| unreachable!())
            .map_err(Into::into)
    }
}

/// Stopping the hub waits for no box: it ends a list and a dial that wait for one,
/// and a terminal that is open, and begins none until it is over.
#[test]
fn stopping_the_hub_waits_for_no_box() {
    use crate::host::RemoteBoxes as _;
    let hub = Hub::hosting();
    let (wake, wakes) = std::sync::mpsc::channel();
    let (asked, was_asked) = std::sync::mpsc::channel();
    let asleep = Arc::new(Asleep {
        wakes: Mutex::new(wakes),
        asked,
        opens: false.into(),
    });
    let reach = Arc::<crate::own_boxes::OwnReach>::default();
    let boxes = Arc::new(crate::screen_link::remote_boxes::HubBoxes::reaching(
        ScreenBoxes::new(Arc::clone(&hub.link)),
        Arc::new(OwnWay::default()),
        Arc::clone(&asleep) as _,
        Arc::clone(&reach),
    ));
    let host = |id: &str| RemoteHost {
        id: id.into(),
        name: "Build box".into(),
        ssh: None,
    };
    let long = Duration::from_secs(600);
    let listing = {
        let (boxes, host) = (Arc::clone(&boxes), host("a"));
        std::thread::spawn(move || boxes.catalog(&host, long).err())
    };
    was_asked.recv().unwrap();
    let dialing = {
        let (boxes, host) = (Arc::clone(&boxes), host("b"));
        std::thread::spawn(move || {
            boxes
                .gateway(&host, true, &PhonePermission::always())
                .err()
                .map(|why| why.detail)
        })
    };
    was_asked.recv_timeout(Duration::from_millis(200)).ok();
    let held = reach.hold();
    let stopping = Some("The computer's phone connection is stopping".to_string());
    assert_eq!(listing.join().unwrap(), stopping);
    assert_eq!(dialing.join().unwrap(), stopping);
    assert_eq!(boxes.catalog(&host("a"), long).err(), stopping);
    drop(held);
    drop(wake);

    while was_asked.try_recv().is_ok() {}
    asleep
        .opens
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let open = boxes
        .gateway(&host("c"), true, &PhonePermission::always())
        .unwrap();
    assert!(was_asked.try_recv().is_err(), "it goes on");
    reach.close();
    was_asked
        .recv_timeout(Duration::from_secs(5))
        .expect("interrupted");
    drop(open);
    assert_eq!(
        boxes
            .gateway(&host("c"), true, &PhonePermission::always())
            .err()
            .map(|why| why.detail),
        stopping
    );
}

/// What a box said before the app came is not shown once the app is gone again.
#[test]
fn an_answer_from_before_the_screen_is_forgotten() {
    use crate::host::RemoteBoxes as _;
    let hub = Hub::hosting();
    let way = Arc::new(OwnWay::default());
    *way.port.lock().unwrap() = Some(22);
    let boxes = crate::screen_link::remote_boxes::HubBoxes::reaching(
        ScreenBoxes::new(Arc::clone(&hub.link)),
        Arc::clone(&way) as _,
        Arc::clone(&way) as _,
        Arc::default(),
    );
    let host = RemoteHost {
        id: REMOTE_BOX.into(),
        name: "Build box".into(),
        ssh: None,
    };
    let list = || {
        boxes
            .catalog(&host, Duration::from_secs(5))
            .map(|it| it.rows.len())
    };
    assert!(list().unwrap() > 0);
    let (desktop, _reached) = desktop();
    let (screen, _) = hub.attach(desktop);
    assert!(list().is_ok());
    drop(screen);
    while hub.link.attached() {
        std::thread::sleep(Duration::from_millis(10));
    }
    way.fails.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(list().is_err(), "the box is asked anew");
}

/// What a phone writes to a chat through the app waits there for the agent's backend.
/// Once the phone is removed the app sees it, and nothing is handed on.
#[test]
fn a_chat_write_through_the_app_ends_with_its_phone() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let hub = Hub::hosting();
    let (own, chats, _) = chats(&hub);
    let (desktop, reached) = desktop();
    let (_screen, _) = hub.attach(desktop);
    let paired = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&paired);
    let permission = PhonePermission::given_while(move || still.load(Ordering::SeqCst));
    let send = |operation: &str| {
        let body = json!({ "text": "hi" });
        chats.request(
            "remote",
            operation,
            body,
            PATIENCE,
            None,
            Asks::Writes(&permission),
        )
    };
    std::thread::scope(|scope| {
        let answer = scope.spawn(|| send("slow"));
        until("the app has it", || reached.chats.asked() == ["slow"]);
        paired.store(false, Ordering::SeqCst);
        assert!(answer.join().unwrap().is_err());
        // `asked` empties what it tells.
        until("the app gives it up", || {
            reached.chats.asked() == ["given up"]
        });
    });
    assert_eq!(
        send("send").unwrap_err(),
        BackendFailure::screen_unreachable()
    );
    assert!(reached.chats.asked().is_empty(), "it is not asked at all");
    assert!(own.asked().is_empty());
}
