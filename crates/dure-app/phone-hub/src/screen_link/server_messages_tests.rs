//! What a phone reads and answers of the agents on a server, all the way: from
//! its connection, through the hub and the link, to the app that asks there.

use super::*;
use crate::agent_chat::{BackendFailure, ChangeTeller, ChatChanges};
use crate::host::ListedBox;
use crate::host::remote_box_tests::{REMOTE_BOX, sessions_reaching};
use crate::permission::Asks;
use crate::personal::{PersonalBackend, not_served};
use crate::screen_link::remote_boxes::ScreenBoxes;
use crate::screen_link::server_messages::{self, ServerMessages};
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::catalog;
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::{
    HubPersonal, HubPersonalAnswer, MAX_PERSONAL_ANSWER_BYTES, PersonalFailure, read_answer,
    read_watch_event,
};
use dure_hub_protocol::watch::WatchSignal;

/// A server as the app reaches it. It keeps what it was asked.
#[derive(Default)]
struct Server {
    asked: Mutex<Vec<(String, String, Value)>>,
    keeps_none: bool,
    watches: Mutex<Vec<ChangeTeller>>,
    gate: Gate,
}

impl Server {
    fn asked(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

/// Holds the app's watches of servers while it is shut, as a slow server does.
#[derive(Default)]
struct Gate {
    shut: Mutex<bool>,
    opened: std::sync::Condvar,
    waiting: AtomicUsize,
}

impl Gate {
    fn pass(&self) {
        let mut shut = self.shut.lock().unwrap();
        self.waiting.fetch_add(1, Ordering::SeqCst);
        while *shut {
            shut = self.opened.wait(shut).unwrap();
        }
    }

    fn open(&self) {
        *self.shut.lock().unwrap() = false;
        self.opened.notify_all();
    }
}

impl ServerMessages for Server {
    fn request(
        &self,
        host_id: &str,
        operation: &str,
        body: Value,
        _: Duration,
        _: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let asked = (host_id.to_string(), operation.to_string(), body);
        self.asked.lock().unwrap().push(asked);
        if self.keeps_none {
            return Err(not_served());
        }
        Ok(said())
    }

    fn changes(&self, _: &str, _: Duration) -> Result<ChatChanges, BackendFailure> {
        self.gate.pass();
        Ok(ChatChanges::told(|tell| {
            self.watches.lock().unwrap().push(tell);
        }))
    }
}

fn said() -> Value {
    json!({ "schemaVersion": 1, "refused": { "refused": "not_found" } })
}

/// The desktop app, and whether it knows of servers' messages.
struct Desktop(Arc<Server>, bool);

impl Answers for Desktop {
    fn serves(&self) -> Vec<String> {
        if self.1 {
            vec![
                wire::SERVER_MESSAGES.into(),
                wire::SERVER_MESSAGES_WATCH.into(),
            ]
        } else {
            vec![wire::CHAT_REQUEST.into()]
        }
    }

    fn answer(&self, serves: &str, stream: LinkStream) {
        match serves {
            wire::SERVER_MESSAGES => server_messages::answer_request(stream, self.0.as_ref()),
            wire::SERVER_MESSAGES_WATCH => server_messages::answer_watch(stream, self.0.as_ref()),
            other => panic!("{other}"),
        }
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        Err("not asked here".to_string())
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// This computer's own backend, which keeps no message yet and is never asked.
struct KeepsNone;

impl PersonalBackend for KeepsNone {
    fn supports_search(&self) -> bool {
        true
    }

    fn has_any(&self) -> bool {
        false
    }

    fn request(
        &self,
        operation: &str,
        _: Value,
        _: Duration,
        _: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        panic!("asked {operation}")
    }

    fn changes(&self, _: Duration) -> Result<ChatChanges, BackendFailure> {
        panic!("watched")
    }
}

fn phones(hub: &Hub) -> TestHub {
    let source = sessions_reaching(Arc::new(ScreenBoxes::new(Arc::clone(&hub.link))));
    TestHub::start(|services| {
        crate::server::HubServices {
            source: Arc::new(source),
            ..services
        }
        .serving_personal(Arc::new(KeepsNone))
        .serving_server_messages(&hub.link)
    })
}

fn answered(phones: &TestHub, request: HubRequest, document: &Value) -> HubPersonalAnswer {
    let mut phone = phones.ask(request);
    let framed = frame::encode(document, MAX_PERSONAL_ANSWER_BYTES).unwrap();
    std::io::Write::write_all(&mut phone, &framed).unwrap();
    std::io::Write::flush(&mut phone).unwrap();
    read_answer(&mut phone).expect("an answer")
}

fn query(box_id: &str) -> HubRequest {
    HubRequest::PersonalQueryV1 {
        box_id: box_id.into(),
    }
}

fn command() -> HubRequest {
    HubRequest::PersonalCommandV1 {
        box_id: REMOTE_BOX.into(),
    }
}

fn list() -> Value {
    json!({ "read": "recent", "kinds": ["dm"], "limit": 50 })
}

fn failed(why: PersonalFailure) -> HubPersonalAnswer {
    HubPersonalAnswer::failed(why)
}

/// Each reaches the app under the server's id, as the operation the windows ask
/// too, and the app's answer comes back as it was. What no server knows of an
/// answer stays here.
#[test]
fn a_phone_reads_and_answers_a_servers_agents_through_the_app() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let answer = answered(&phones, query(REMOTE_BOX), &list());
    assert_eq!(answer, HubPersonalAnswer::result(said()));
    let post = json!({
        "do": "post", "conversation": "cnv-1", "body": "B, please.", "clientId": "c-1",
        "readThrough": 9,
    });
    let answer = answered(&phones, command(), &post);
    assert_eq!(answer, HubPersonalAnswer::result(said()));
    let asked = server.asked();
    let [(first, queried, question), (second, commanded, done)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!([first, second], [REMOTE_BOX, REMOTE_BOX]);
    assert_eq!(queried, "team.personal_query");
    assert_eq!(question["query"], list());
    assert_eq!(commanded, "team.personal_command");
    let sent = json!({
        "do": "post", "conversation": "cnv-1", "body": "B, please.", "clientId": "c-1",
    });
    assert_eq!(done["command"], sent);
}

/// What the phone reads of a message goes to an app that takes it, and an
/// older one, which would refuse the question, is asked without it.
#[test]
fn an_app_is_told_what_a_phone_reads_only_where_it_takes_that() {
    struct Newer(Desktop);
    impl Answers for Newer {
        fn serves(&self) -> Vec<String> {
            let mut serves = self.0.serves();
            serves.push(wire::SERVER_MESSAGES_READS.into());
            serves
        }
        fn answer(&self, serves: &str, stream: LinkStream) {
            self.0.answer(serves, stream);
        }
        fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String> {
            self.0.remote_rows(host_id, within)
        }
        fn terminal_widths(&self, widths: Snapshot) {
            self.0.terminal_widths(widths);
        }
    }
    let reads = json!(["messages.replace.v1"]);
    let timeline = json!({
        "read": "timeline", "conversation": "cnv-1", "range": "latest", "limit": 50, "reads": reads,
    });
    for (takes, told) in [(false, None), (true, Some(reads.clone()))] {
        let hub = Hub::hosting();
        let server = Arc::new(Server::default());
        let desktop = Desktop(Arc::clone(&server), true);
        let _screen = if takes {
            hub.attach(Arc::new(Newer(desktop)))
        } else {
            hub.attach(Arc::new(desktop))
        };
        let answer = answered(&phones(&hub), query(REMOTE_BOX), &timeline);
        assert_eq!(answer, HubPersonalAnswer::result(said()));
        let (_, _, body) = &server.asked()[0];
        assert_eq!(body.get("reads").cloned(), told);
        assert!(body["query"].get("reads").is_none(), "{body}");
    }
}

/// A targeted reply to a server goes only to an app that checks the server's
/// `conversations.ask.v1` capability; an older app is not sent it (#4837).
#[test]
fn a_targeted_reply_on_a_server_goes_only_to_an_app_that_checks_answers() {
    struct Newer(Desktop);
    impl Answers for Newer {
        fn serves(&self) -> Vec<String> {
            let mut serves = self.0.serves();
            serves.push(wire::SERVER_MESSAGES_ANSWERS.into());
            serves
        }
        fn answer(&self, serves: &str, stream: LinkStream) {
            self.0.answer(serves, stream);
        }
        fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String> {
            self.0.remote_rows(host_id, within)
        }
        fn terminal_widths(&self, widths: Snapshot) {
            self.0.terminal_widths(widths);
        }
    }
    let reply = json!({
        "do": "post",
        "conversation": "cnv-1",
        "body": "Yes, that one.",
        "clientId": "c-reply-1",
        "answers": { "seq": 2 }
    });
    let hub = Hub::hosting();
    // Disconnected screen stays distinct from an unsupported older app.
    let disconnected = answered(&phones(&hub), command(), &reply);
    assert_eq!(
        disconnected,
        HubPersonalAnswer::failed(PersonalFailure::Unavailable)
    );

    let older_server = Arc::new(Server::default());
    let _older_screen = hub.attach(Arc::new(Desktop(Arc::clone(&older_server), true)));
    let refused = answered(&phones(&hub), command(), &reply);
    assert_eq!(
        refused,
        HubPersonalAnswer::failed(PersonalFailure::InvalidRequest)
    );
    assert!(older_server.asked().is_empty());

    // An older app that lacks server-messages altogether still reports RemoteUnsupported.
    let ancient_server = Arc::new(Server::default());
    let _ancient_screen = hub.attach(Arc::new(Desktop(Arc::clone(&ancient_server), false)));
    let unsupported = answered(&phones(&hub), command(), &reply);
    assert_eq!(
        unsupported,
        HubPersonalAnswer::failed(PersonalFailure::RemoteUnsupported)
    );
    assert!(ancient_server.asked().is_empty());

    let hub = Hub::hosting();
    let newer_server = Arc::new(Server::default());
    let _newer_screen = hub.attach(Arc::new(Newer(Desktop(Arc::clone(&newer_server), true))));
    let ok = answered(&phones(&hub), command(), &reply);
    assert_eq!(ok, HubPersonalAnswer::result(said()));
    let asked = newer_server.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].2["command"]["answers"], json!({ "seq": 2 }));
}

#[test]
fn a_watch_on_a_server_tells_of_each_change_there() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let mut phone = phones.ask(HubRequest::PersonalWatchV1 {
        box_id: REMOTE_BOX.into(),
    });
    let mut next = || read_watch_event(&mut phone).map(|event| event.signal);
    assert_eq!(next(), Ok(WatchSignal::Watching));
    let tell = server.watches.lock().unwrap().pop().expect("a watch");
    assert!(tell.changed());
    assert_eq!(next(), Ok(WatchSignal::Changed));
    drop(tell);
    assert!(next().is_err(), "it ended");
}

/// Files stay on the server for now, and it is not asked for them.
#[test]
fn no_file_goes_to_a_server_or_comes_from_it() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let file = json!({
        "read": "file", "conversation": "cnv-1", "seq": 9, "attachment": "att-1", "offset": 0,
        "limit": 5,
    });
    let upload = json!({ "do": "upload_end", "upload": "0f1e" });
    let none = failed(PersonalFailure::RemoteUnsupported);
    assert_eq!(answered(&phones, query(REMOTE_BOX), &file), none);
    assert_eq!(answered(&phones, command(), &upload), none);
    assert_eq!(server.asked(), []);
}

/// Without the app the server can't be reached, which may pass. An app from
/// before this, and a server that keeps no messages, have none to show.
#[test]
fn a_phone_tells_a_server_out_of_reach_from_one_with_nothing_to_show() {
    let hub = Hub::hosting();
    let phones = phones(&hub);
    let ask = || answered(&phones, query(REMOTE_BOX), &list());
    assert_eq!(ask(), failed(PersonalFailure::Unavailable));
    let none = failed(PersonalFailure::RemoteUnsupported);
    for (knows, keeps_none) in [(false, false), (true, true)] {
        let server = Arc::new(Server {
            keeps_none,
            ..Server::default()
        });
        let (screen, ended) = hub.attach(Arc::new(Desktop(Arc::clone(&server), knows)));
        assert_eq!(ask(), none, "knows {knows}");
        // An app from before this is never asked; a server that keeps nothing says so.
        assert_eq!(server.asked().len(), usize::from(knows), "knows {knows}");
        drop(screen);
        let _ = ended.recv_timeout(Duration::from_secs(5));
    }
}

/// An older app refuses even open when the server names no person yet.
/// The hub passes that refusal on without asking the local backend.
#[test]
fn opening_on_a_server_that_keeps_nothing_still_goes_through_the_app() {
    let hub = Hub::hosting();
    let server = Arc::new(Server {
        keeps_none: true,
        ..Server::default()
    });
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let open = json!({ "do": "open", "agentId": "agent-login" });
    assert_eq!(
        answered(&phones, command(), &open),
        failed(PersonalFailure::RemoteUnsupported)
    );
    assert_eq!(
        server.asked(),
        [(
            REMOTE_BOX.into(),
            "team.personal_open".into(),
            json!({ "schemaVersion": 1, "agentId": "agent-login" })
        )]
    );
}

/// A hub with this beside an app from before it: the app is sent neither new
/// kind, and a phone's read and watch of a server both hear at once that it
/// keeps nothing. The phone then shows what it showed before servers, with no
/// error, and doesn't watch it (#3203).
#[test]
fn an_app_from_before_this_is_sent_neither_kind_and_a_phone_hears_there_is_nothing() {
    let hub = Hub::hosting();
    let phones = phones(&hub);
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), false)));
    let asked = Instant::now();
    let nothing = PersonalFailure::RemoteUnsupported;
    assert_eq!(
        answered(&phones, query(REMOTE_BOX), &list()),
        failed(nothing)
    );
    let post = json!({
        "do": "post", "conversation": "cnv-1", "body": "B, please.", "clientId": "c-1",
    });
    assert_eq!(answered(&phones, command(), &post), failed(nothing));
    let mut watch = phones.ask(HubRequest::PersonalWatchV1 {
        box_id: REMOTE_BOX.into(),
    });
    let event = read_watch_event(&mut watch).expect("an answer");
    assert_eq!(
        (event.signal, event.failed),
        (WatchSignal::Refused, Some(nothing))
    );
    assert!(server.asked().is_empty(), "the app was asked nothing");
    assert!(server.watches.lock().unwrap().is_empty());
    // Far under the 16 s a question may be given.
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "{:?}",
        asked.elapsed()
    );
}

/// A phone from before servers asks this computer's own box while the app is
/// closed, since messages are offered then too: its read and its watch hear at
/// once that there is nothing, and the watch is refused before it is taken, so
/// that phone waits longer each time, up to a minute (#3203).
#[test]
fn a_phone_from_before_servers_hears_at_once_that_its_computer_keeps_nothing() {
    let hub = Hub::hosting();
    let phones = phones(&hub);
    let asked = Instant::now();
    let offered = catalog::read(&mut phones.ask(HubRequest::Catalog)).unwrap();
    assert_eq!(offered.personal, Some(HubPersonal::SERVED));
    let nothing = PersonalFailure::RemoteUnsupported;
    assert_eq!(answered(&phones, query(BOX_ID), &list()), failed(nothing));
    let mut watch = phones.ask(HubRequest::PersonalWatchV1 {
        box_id: BOX_ID.into(),
    });
    let event = read_watch_event(&mut watch).expect("an answer");
    assert_eq!(
        (event.signal, event.failed),
        (WatchSignal::Refused, Some(nothing))
    );
    assert!(read_watch_event(&mut watch).is_err(), "it ended there");
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "{:?}",
        asked.elapsed()
    );
}

/// With no message on this computer, a phone is offered them also while no app
/// is there: it then hears that a server can't be reached, and keeps what it
/// read of it. This computer's own backend stays unasked.
#[test]
fn messages_are_offered_where_only_a_server_may_have_some() {
    let hub = Hub::hosting();
    let phones = phones(&hub);
    let offered = || {
        catalog::read(&mut phones.ask(HubRequest::Catalog))
            .unwrap()
            .personal
    };
    assert_eq!(offered(), Some(HubPersonal::SERVED));
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(server, true)));
    assert_eq!(offered(), Some(HubPersonal::SERVED));
    let own = answered(&phones, query(BOX_ID), &list());
    assert_eq!(own, failed(PersonalFailure::RemoteUnsupported));
}

/// A server that runs only chat agents is in no row of this computer's: the app
/// knows it by its backend, and is asked all the same.
#[test]
fn a_server_known_only_to_the_app_is_asked_through_it() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let answer = answered(&phones, query("chats-only"), &list());
    assert_eq!(answer, HubPersonalAnswer::result(said()));
    let asked = server.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "chats-only");
}

/// However many phones watch a server, the app follows it once: each phone
/// hears each change, the app's watch is let go once the last phone went, and
/// when it ends, every phone's ends.
#[test]
fn phones_that_watch_one_server_share_the_apps_watch_of_it() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let phones = phones(&hub);
    let watch = || {
        let mut phone = phones.ask(HubRequest::PersonalWatchV1 {
            box_id: REMOTE_BOX.into(),
        });
        assert_eq!(
            read_watch_event(&mut phone).map(|event| event.signal),
            Ok(WatchSignal::Watching)
        );
        phone
    };
    let (mut first, mut second) = (watch(), watch());
    let tell = server.watches.lock().unwrap().pop().expect("a watch");
    assert!(
        server.watches.lock().unwrap().is_empty(),
        "one watch of the server"
    );
    assert!(tell.changed());
    for phone in [&mut first, &mut second] {
        let heard = read_watch_event(phone).map(|event| event.signal);
        assert_eq!(heard, Ok(WatchSignal::Changed));
    }
    drop(tell);
    for phone in [&mut first, &mut second] {
        assert!(
            read_watch_event(phone).is_err(),
            "it ended with the server's"
        );
    }

    let (third, fourth) = (watch(), watch());
    let tell = server.watches.lock().unwrap().pop().expect("a new watch");
    drop((third, fourth));
    let until = Instant::now() + Duration::from_secs(10);
    while tell.changed() {
        assert!(Instant::now() < until, "the app's watch was let go");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A hub follows at most eight servers at a time, those still being opened
/// among them, however many phones ask at once: the link's other streams stay
/// for chats and terminals. A ninth is read all the same.
#[test]
fn no_more_servers_are_followed_at_once_than_the_link_can_spare() {
    let hub = Hub::hosting();
    let server = Arc::new(Server::default());
    *server.gate.shut.lock().unwrap() = true;
    let (_screen, _) = hub.attach(Arc::new(Desktop(Arc::clone(&server), true)));
    let servers = Arc::new(server_messages::ServerLink::new(Arc::clone(&hub.link)));
    let follow = |n: usize| {
        let messages =
            server_messages::ScreenMessages::new(Arc::clone(&servers), &format!("s-{n}"));
        move || messages.changes(Duration::from_secs(10)).map(drop)
    };
    let waiting: Vec<_> = (0..8).map(|n| std::thread::spawn(follow(n))).collect();
    let until = Instant::now() + Duration::from_secs(10);
    while server.gate.waiting.load(Ordering::SeqCst) < 8 {
        assert!(Instant::now() < until, "eight watches are being opened");
        std::thread::sleep(Duration::from_millis(20));
    }
    let refused = follow(8)().expect_err("a ninth server is not followed");
    assert_eq!(refused.code, BackendFailure::screen_unreachable().code);
    // It is still read: a phone reads it whenever its watch ends.
    let ninth = server_messages::ScreenMessages::new(Arc::clone(&servers), "s-8");
    let read = ninth.request(
        "team.personal_query",
        list(),
        Duration::from_secs(5),
        Asks::Reads,
    );
    assert_eq!(read.expect("the ninth server is read"), said());
    assert_eq!(server.asked()[0].0, "s-8");
    server.gate.open();
    for each in waiting {
        assert!(each.join().unwrap().is_ok());
    }
}

/// The same server a phone can ask through the app for messages never
/// receives a secret, even when the phone names its actual agent.
#[test]
fn a_secret_for_another_computer_stops_here_before_the_app_or_ssh() {
    use crate::secret::{LocalSecrets, SecretPhone};
    use dure_hub_protocol::secret::{
        self, Action, Header, Lifetime, Outgoing, Refusal, Reply, Request, Submission,
    };
    struct LocalOnly;
    impl LocalSecrets for LocalOnly {
        fn request(&self, _: &SecretPhone<'_>, request: Request) -> crate::secret::Outcome {
            assert!(matches!(&request, Request::Give(give, _) if give.agent_id == "remote-agent"));
            drop(request);
            Ok(Reply::Refused {
                reason: Refusal::TargetUnavailable,
            })
        }
    }
    struct ObservedDesktop(Desktop, AtomicUsize);
    impl Answers for ObservedDesktop {
        fn serves(&self) -> Vec<String> {
            self.0.serves()
        }
        fn answer(&self, serves: &str, stream: LinkStream) {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.answer(serves, stream);
        }
        fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Err("no rows".into())
        }
        fn terminal_widths(&self, _: Snapshot) {}
    }
    let hub = Hub::hosting();
    let ssh = Arc::new(Server::default());
    let app = Arc::new(ObservedDesktop(
        Desktop(ssh.clone(), true),
        AtomicUsize::new(0),
    ));
    let (_screen, _) = hub.attach(app.clone());
    let source = sessions_reaching(Arc::new(ScreenBoxes::new(Arc::clone(&hub.link))));
    let phones = TestHub::start(|services| {
        crate::server::HubServices {
            source: Arc::new(source),
            ..services
        }
        .serving_personal(Arc::new(KeepsNone))
        .serving_server_messages(&hub.link)
        .serving_local_secrets(Arc::new(LocalOnly))
    });
    assert!(
        catalog::read(&mut phones.ask(HubRequest::Catalog))
            .unwrap()
            .personal
            .unwrap()
            .secret_v1
    );
    assert_eq!(
        answered(&phones, query(REMOTE_BOX), &list()),
        HubPersonalAnswer::result(said())
    );
    assert_eq!(ssh.asked().len(), 1);
    assert!(app.1.swap(0, Ordering::SeqCst) > 0);
    let mut phone = phones.ask(HubRequest::SecretV1);
    assert!(secret::read_reply(&mut phone).unwrap() == Reply::Ready {});
    let header = Header::Give(Submission {
        submission_id: "submission".into(),
        agent_id: "remote-agent".into(),
        conversation: "remote-direct".into(),
        action: Action::Answer { seq: 9 },
        lifetime: Lifetime::Once {},
    });
    Outgoing::new(&header, &[b'x'; 32])
        .unwrap()
        .send(&mut phone)
        .unwrap();
    assert!(
        secret::read_reply(&mut phone).unwrap()
            == Reply::Refused {
                reason: Refusal::TargetUnavailable
            }
    );
    assert_eq!(app.1.load(Ordering::SeqCst), 0);
    assert!(ssh.asked().is_empty());
}
