//! Both halves against each other, over a real socket.

use super::desktop::DesktopScreen;
use super::hub::{HubLink, Published, ScreenSink, Unanswered};
use super::screen::{self, Answers, AttachError, Attachment, Dial, Ended};
use super::wire::{self, Detached, Greeting, Refusal, Stream};
use super::*;
use crate::alerts::AlertRules;
use crate::box_access::BoxAccess;
use crate::folder_questions::{AnsweringPhone, FolderAnswers, FolderQuestionState};
use crate::host::ListedBox;
use crate::layout::{LayoutState, ServerBox, SidebarLayout};
use crate::permission::Asks;
use crate::roundtrip::Deliver;
use crate::ssh_key_asks::{KeyAnswers, KeyAskState};
use crate::start_agent::LaunchOfferState;
use crate::terminal_width::{Observation, Route, Snapshot, TerminalWidths};
use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, FolderQuestionServer, HubFolderAnswerResult,
    HubFolderQuestion,
};
use dure_hub_protocol::frame;
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::offer::HostMachine;
use dure_hub_protocol::ssh_key_ask::{
    HubSshKeyAnswerResult, HubSshKeyAsk, SshKeyAnswer, SshKeyAnswerOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// What the screen reaches over SSH: remote boxes, and chats on other backends.
#[path = "reach_tests.rs"]
mod reach;
#[path = "server_messages_tests.rs"]
mod servers;

/// A kind of round trip that only these tests have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Probe(String);

impl RoundTrip for Probe {
    const PREFIX: &'static str = "probe";
    const EVENT: &'static str = "hub://probe";
    const DEADLINE: Duration = Duration::from_millis(1_500);

    fn timed_out() -> Self {
        Self("timed out".into())
    }

    fn undeliverable() -> Self {
        Self("undeliverable".into())
    }
}

impl ScreenKind for Probe {
    fn encode_answer(&self) -> Result<Vec<u8>, FrameError> {
        frame::encode(self, wire::MAX_REQUEST_BYTES)
    }

    fn read_answer(reader: &mut impl Read) -> Option<Self> {
        frame::read(reader, wire::MAX_REQUEST_BYTES).ok()
    }
}

/// What the hub's host was given, in order.
#[derive(Default)]
struct Recorded {
    told: Mutex<Vec<String>>,
    /// How the last layout's remote boxes are reached.
    reached: Mutex<Vec<BoxAccess>>,
    paused: Mutex<Option<Pause>>,
}

/// The host waits, while it is told something, before it records it.
struct Pause {
    on: String,
    reached: Sender<()>,
    resume: Receiver<()>,
}

/// How long a paused host waits for a test that cannot resume it.
const PAUSE: Duration = Duration::from_millis(300);

impl Recorded {
    fn add(&self, what: String) {
        let paused = self
            .paused
            .lock()
            .unwrap()
            .take_if(|pause| what.starts_with(pause.on.as_str()));
        if let Some(pause) = paused {
            pause.reached.send(()).unwrap();
            let _ = pause.resume.recv_timeout(PAUSE);
        }
        self.told.lock().unwrap().push(what);
    }

    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.told.lock().unwrap())
    }

    /// The next time the host is told something that starts with `on`, it
    /// waits before recording it: until the sender resumes it, or for
    /// [`PAUSE`]. The receiver hears when it starts to wait.
    fn pause(&self, on: &str) -> (Receiver<()>, Sender<()>) {
        let (reached, reaching) = channel();
        let (resume, resumed) = channel();
        *self.paused.lock().unwrap() = Some(Pause {
            on: on.into(),
            reached,
            resume: resumed,
        });
        (reaching, resume)
    }
}

impl Published for Recorded {
    fn layout(&self, layout: SidebarLayout, box_access: Vec<BoxAccess>) {
        *self.reached.lock().unwrap() = box_access;
        let boxes: String = layout
            .remote_hosts
            .iter()
            .map(|host| format!(" {}", serde_json::to_string(host).unwrap()))
            .collect();
        let accounts: String = layout
            .box_accounts
            .iter()
            .map(|named| format!(" {}={}", named.box_id, named.account.user))
            .collect();
        let order = layout.desktop_order.join(",");
        self.add(format!("layout {order}{boxes}{accounts}"));
    }

    fn launch_offer(&self, offer: HubLaunchOffer) {
        self.add(format!("offer {}", offer.published));
    }

    fn alert_rules(&self, rules: AlertRules) {
        self.add(format!("rules {}", rules.agent_messages));
    }

    fn ssh_key_asks(&self, asks: Vec<HubSshKeyAsk>) {
        let hosts: Vec<&str> = asks.iter().map(|ask| ask.host_id.as_str()).collect();
        self.add(format!("asks {}", hosts.join(",")));
    }

    fn folder_questions(&self, questions: Vec<HubFolderQuestion>) {
        let starts: Vec<String> = questions
            .iter()
            .map(|question| match &question.server {
                Some(server) => format!("{}@{}", question.operation_id, server.name),
                None => question.operation_id.clone(),
            })
            .collect();
        self.add(format!("folders {}", starts.join(",")));
    }

    fn screen_left(&self) {
        self.add("left".into());
    }
}

struct Hub {
    link: Arc<HubLink>,
    recorded: Arc<Recorded>,
    widths: Arc<TerminalWidths>,
    path: PathBuf,
    _root: tempfile::TempDir,
}

impl Hub {
    /// A hub whose home belongs to `stable`, behind a real socket.
    fn hosting() -> Self {
        Self::hosting_with(Duration::from_secs(5))
    }

    fn hosting_with(write_limit: Duration) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("screen.sock");
        let recorded = Arc::new(Recorded::default());
        let widths = Arc::new(TerminalWidths::default());
        let link = HubLink::with_write_limit(
            "g-1".into(),
            recorded.clone(),
            Arc::clone(&widths),
            write_limit,
        );
        link.set_owner(Some("stable".into()));
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::spawn({
            let link = Arc::clone(&link);
            move || {
                for stream in listener.incoming() {
                    let link = Arc::clone(&link);
                    std::thread::spawn(move || link.serve(stream.unwrap()));
                }
            }
        });
        Self {
            link,
            recorded,
            widths,
            path,
            _root: root,
        }
    }

    fn attach(&self, answers: Arc<dyn Answers>) -> (Attachment, Receiver<Ended>) {
        let (ended, end) = channel();
        let attachment = screen::attach(
            Arc::new(Path(self.path.clone())),
            "stable",
            "g-1",
            answers,
            // Most tests do not watch how it ended.
            move |how| {
                let _ = ended.send(how);
            },
        )
        .expect("the hub takes its owner's screen");
        (attachment, end)
    }

    fn ask(&self, question: &str) -> Probe {
        ScreenSink::<Probe>::new(Arc::clone(&self.link)).deliver(
            json!({ "q": question }),
            &crate::permission::PhonePermission::always(),
        )
    }

    /// A control stream a test speaks on itself.
    fn control(&self, channel: &str, generation: &str) -> (UnixStream, Greeting) {
        self.control_serving(channel, generation, Probe::PREFIX)
    }

    fn control_serving(
        &self,
        channel: &str,
        generation: &str,
        serves: &str,
    ) -> (UnixStream, Greeting) {
        let mut stream = UnixStream::connect(&self.path).unwrap();
        let hello = wire::encode_hello(Stream::Control {
            channel: channel.into(),
            generation: generation.into(),
            serves: vec![serves.into()],
        })
        .unwrap();
        stream.write_all(&hello).unwrap();
        let greeting = frame::read(&mut stream, wire::MAX_CONTROL_BYTES).unwrap();
        (stream, greeting)
    }
}

struct Path(PathBuf);

impl Dial for Path {
    fn dial(&self) -> io::Result<UnixStream> {
        UnixStream::connect(&self.0)
    }
}

/// A screen that answers the probe with `answer`.
struct Answering<F> {
    serves: Vec<String>,
    answer: F,
    widths: Mutex<Sender<Snapshot>>,
}

fn answering<F>(answer: F) -> (Arc<dyn Answers>, Receiver<Snapshot>)
where
    F: Fn(UnixStream) + Send + Sync + 'static,
{
    let (widths, told) = channel();
    let screen = Answering {
        serves: vec![Probe::PREFIX.into()],
        answer,
        widths: Mutex::new(widths),
    };
    (Arc::new(screen), told)
}

/// A screen that answers each probe with what was asked and how long it had.
fn echoing() -> Arc<dyn Answers> {
    answering(|stream| {
        screen::answer_round_trip(stream, |question, within, _| {
            Probe(format!(
                "{} in {}",
                question["q"].as_str().unwrap(),
                within.as_millis()
            ))
        });
    })
    .0
}

impl<F: Fn(UnixStream) + Send + Sync + 'static> Answers for Answering<F> {
    fn serves(&self) -> Vec<String> {
        self.serves.clone()
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        assert_eq!(serves, Probe::PREFIX);
        (self.answer)(stream);
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        panic!("no test of the link itself lists a remote box")
    }

    fn terminal_widths(&self, snapshot: Snapshot) {
        let _ = self.widths.lock().unwrap().send(snapshot);
    }
}

#[track_caller]
fn until(what: &str, reached: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !reached() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn layout(desktop: &str) -> SidebarLayout {
    SidebarLayout {
        desktop_order: vec![desktop.into()],
        ..Default::default()
    }
}

const SOON: Duration = Duration::from_millis(700);

#[test]
fn a_question_is_answered_by_the_screen_within_the_time_it_is_given() {
    let hub = Hub::hosting();
    let (_screen, _) = hub.attach(echoing());

    let Probe(answer) = hub.ask("status");
    let within: u64 = answer
        .strip_prefix("status in ")
        .unwrap_or_else(|| panic!("{answer}"))
        .parse()
        .unwrap();
    // The kind's 1,500 ms, less what the hub keeps to pass the answer on.
    assert!((1_000..=1_250).contains(&within), "{within}");
}

#[test]
fn only_the_owners_screen_of_this_backend_is_taken() {
    let hub = Hub::hosting();
    for (channel, generation, code) in [
        ("dev", "g-1", Refusal::NotOwner),
        ("stable", "g-0", Refusal::GenerationMismatch),
    ] {
        let (_, greeting) = hub.control(channel, generation);
        assert_eq!(greeting, Greeting::Refused { code });
        let refused = screen::attach(
            Arc::new(Path(hub.path.clone())),
            channel,
            generation,
            echoing(),
            |_| panic!("it never attached"),
        )
        .expect_err("refused");
        assert!(matches!(refused, AttachError::Refused(given) if given == code));
    }

    let mut later = UnixStream::connect(&hub.path).unwrap();
    let hello = json!({ "screen_link_version": 2, "stream": "control" });
    later
        .write_all(&frame::encode(&hello, wire::MAX_REQUEST_BYTES).unwrap())
        .unwrap();
    assert_eq!(
        frame::read::<Greeting, _>(&mut later, wire::MAX_CONTROL_BYTES).unwrap(),
        Greeting::Refused {
            code: Refusal::VersionUnsupported
        }
    );

    assert!(!hub.link.attached());
    assert!(hub.recorded.take().is_empty());
    hub.link.close();
    let (_, greeting) = hub.control("stable", "g-1");
    assert_eq!(
        greeting,
        Greeting::Refused {
            code: Refusal::NotHosting
        }
    );
}

/// What another channel says after its refusal is not kept.
#[test]
fn another_channels_layout_is_never_kept() {
    let hub = Hub::hosting();
    let (mut stream, _) = hub.control("dev", "g-1");
    let message = wire::FromScreen::Layout {
        layout: layout("Theirs"),
        box_access: Vec::new(),
    };
    let _ = stream.write_all(&frame::encode(&message, wire::MAX_CONTROL_BYTES).unwrap());
    let (screen, _) = hub.attach(echoing());
    screen.publish_layout(layout("Ours"));
    until("the owner's layout", || !hub.recorded.told().is_empty());
    assert_eq!(hub.recorded.take(), ["layout Ours"]);
}

/// Attaching by itself publishes nothing: a window that has published nothing
/// yet must not empty what the hub keeps.
#[test]
fn a_screen_publishes_only_what_it_is_told_to() {
    let hub = Hub::hosting();
    let (screen, _) = hub.attach(echoing());
    assert!(hub.ask("settled").0.starts_with("settled"));
    assert!(hub.recorded.take().is_empty());

    screen.publish_launch_offer(HubLaunchOffer::unpublished());
    screen.publish_layout(layout("Workspace"));
    until("both", || hub.recorded.told().len() == 2);
    let mut both = hub.recorded.take();
    both.sort();
    assert_eq!(both, ["layout Workspace", "offer false"]);

    drop(screen);
    until("the screen left", || !hub.link.attached());
    assert_eq!(hub.recorded.take(), ["left"], "told as it left");
}

/// The main window publishes when something changes, and the app may attach
/// before or after that, and again later.
#[test]
fn each_attachment_is_told_what_the_main_window_published_so_far() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let (sidebar, offer) = (LayoutState::default(), LaunchOfferState::default());
    let attach = || {
        let (attachment, _) = hub.attach(echoing());
        let attachment = Arc::new(attachment);
        desktop.attaching();
        desktop.attached(
            &attachment,
            &sidebar,
            &offer,
            &KeyAskState::default(),
            &FolderQuestionState::default(),
            false,
        );
        attachment
    };
    let told = |what: &[&str]| {
        until(&format!("{what:?}"), || hub.recorded.told() == what);
        hub.recorded.take();
    };

    let first = attach();
    // Time for the hub to hear of something nobody published.
    std::thread::sleep(Duration::from_millis(100));
    assert!(hub.recorded.take().is_empty(), "nothing was published yet");
    desktop.publish_layout(&sidebar, layout("Work"));
    told(&["layout Work"]);
    assert_eq!(sidebar.get(), layout("Work"));
    drop(first);
    told(&["left"]);

    desktop.publish_layout(&sidebar, layout("Later"));
    desktop.publish_launch_offer(&offer, HubLaunchOffer::published(Vec::new(), Vec::new()));
    let _second = attach();
    told(&["layout Later", "offer true"]);
}

/// The proofs come as the app reaches each server, before the main window
/// published its sidebar or after. The hub hears only what names another box.
#[test]
fn the_hub_hears_a_server_s_account_once_the_app_proved_it() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let sidebar = LayoutState::default();
    let (attachment, _) = hub.attach(echoing());
    let attachment = Arc::new(attachment);
    desktop.attaching();
    desktop.attached(
        &attachment,
        &sidebar,
        &LaunchOfferState::default(),
        &KeyAskState::default(),
        &FolderQuestionState::default(),
        false,
    );
    let proved = |profiles: &[&str]| {
        let machine = |user: &str| HostMachine {
            user: user.into(),
            host_key_fingerprints: vec![dure_hub_protocol::fingerprint::of_der(b"its key")],
        };
        let accounts = profiles.iter().map(|id| ((*id).into(), machine(id)));
        desktop.accounts_are(&sidebar, accounts.collect());
    };
    let told = |what: &[&str]| {
        until(&format!("{what:?}"), || hub.recorded.told() == what);
        hub.recorded.take();
    };

    proved(&["build"]);
    let server = |box_id: &str, profile: &str| ServerBox {
        box_id: box_id.into(),
        backend_profile_id: profile.into(),
        name: None,
    };
    desktop.publish_layout(
        &sidebar,
        SidebarLayout {
            servers: vec![server("box-1", "build"), server("box-2", "web")],
            ..layout("Work")
        },
    );
    told(&["layout Work box-1=build"]);
    // A profile of no Host in the sidebar.
    proved(&["build", "unlisted"]);
    proved(&["build", "web"]);
    told(&["layout Work box-1=build box-2=web"]);
    proved(&["web"]);
    told(&["layout Work box-2=web"]);
}

fn key_ask(host_id: &str) -> HubSshKeyAsk {
    HubSshKeyAsk {
        host_id: host_id.into(),
        host_label: Some("Build box".into()),
        name: "[db.example]:2222".into(),
        key_type: "ssh-ed25519".into(),
        fingerprint: "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A".into(),
        since: "2026-12-15T03:01:00Z".into(),
        asked_by: None,
        plain: true,
    }
}

/// The server keys that wait on the person go to the hub on each change and
/// again on each attachment, and this app's own hub keeps them too. The
/// hub's record of them ends with the screen, which alone answers them.
#[test]
fn each_attachment_is_told_the_keys_that_wait_on_the_person() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let (sidebar, offer, asks) = (
        LayoutState::default(),
        LaunchOfferState::default(),
        KeyAskState::default(),
    );
    let attach = || {
        let (attachment, _) = hub.attach(echoing());
        let attachment = Arc::new(attachment);
        desktop.attaching();
        desktop.attached(
            &attachment,
            &sidebar,
            &offer,
            &asks,
            &FolderQuestionState::default(),
            false,
        );
        attachment
    };
    let told = |what: &[&str]| {
        until(&format!("{what:?}"), || hub.recorded.told() == what);
        hub.recorded.take();
    };

    let first = attach();
    desktop.publish_ssh_key_asks(&asks, vec![key_ask("host-1")]);
    told(&["asks host-1"]);
    assert_eq!(asks.get(), [key_ask("host-1")]);
    drop(first);
    told(&["left"]);

    desktop.publish_ssh_key_asks(&asks, vec![key_ask("host-1"), key_ask("host-2")]);
    let _second = attach();
    told(&["asks host-1,host-2"]);
}

/// A screen that answers each key answer with `outcome`, and records them.
struct KeyScreen {
    outcome: SshKeyAnswerOutcome,
    answered: Mutex<Vec<SshKeyAnswer>>,
}

impl Answers for KeyScreen {
    fn serves(&self) -> Vec<String> {
        vec![wire::SSH_KEY_ANSWER.into()]
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        assert_eq!(serves, wire::SSH_KEY_ANSWER);
        key_asks::answer_key(stream, |answer, _| {
            self.answered.lock().unwrap().push(answer.clone());
            HubSshKeyAnswerResult::new(self.outcome)
        });
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        panic!("no remote box is listed")
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// A phone's key answer reaches the attached screen on a stream of its own
/// and comes back as the screen answered it. With no screen, nothing is
/// trusted, and the phone hears so at once.
#[test]
fn a_phones_key_answer_is_answered_by_the_screen() {
    let hub = Hub::hosting();
    let answers = key_asks::ScreenKeyAnswers::new(Arc::clone(&hub.link));
    let answer = SshKeyAnswer {
        host_id: "host-1".into(),
        name: "[db.example]:2222".into(),
        fingerprint: "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A".into(),
        since: "2026-12-15T03:01:00Z".into(),
        accept: true,
    };

    let unanswered = answers.answer(&answer, &crate::permission::PhonePermission::always());
    assert_eq!(
        unanswered.outcome,
        SshKeyAnswerOutcome::Refused,
        "{unanswered:?}"
    );
    assert!(unanswered.advice.unwrap().contains("nothing was trusted"));

    let screen = Arc::new(KeyScreen {
        outcome: SshKeyAnswerOutcome::Accepted,
        answered: Mutex::default(),
    });
    let (_attachment, _) = hub.attach(screen.clone());
    until("the screen attached", || hub.link.attached());
    assert_eq!(
        answers.answer(&answer, &crate::permission::PhonePermission::always()),
        HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Accepted)
    );
    assert_eq!(*screen.answered.lock().unwrap(), [answer]);
}

fn folder_question(operation_id: &str) -> HubFolderQuestion {
    HubFolderQuestion {
        operation_id: operation_id.into(),
        folder: "/Users/dev/outside".into(),
        provider_id: "claude".into(),
        account: None,
        provider_name: None,
        account_name: None,
        agent_name: "outside".into(),
        asked_by: None,
        schedule: None,
        moves: false,
        account_gone: false,
        server: None,
    }
}

/// The starts that wait for a folder's trust go to the hub on each change and
/// again on each attachment, as the server keys do.
#[test]
fn each_attachment_is_told_the_starts_that_wait_for_a_folder() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let questions = FolderQuestionState::default();
    let attach = || {
        let (attachment, _) = hub.attach(echoing());
        let attachment = Arc::new(attachment);
        desktop.attaching();
        desktop.attached(
            &attachment,
            &LayoutState::default(),
            &LaunchOfferState::default(),
            &KeyAskState::default(),
            &questions,
            false,
        );
        attachment
    };
    let told = |what: &[&str]| {
        until(&format!("{what:?}"), || hub.recorded.told() == what);
        hub.recorded.take();
    };

    let first = attach();
    desktop.publish_folder_questions(&questions, vec![folder_question("start-1")]);
    told(&["folders start-1"]);
    drop(first);
    told(&["left"]);

    let on_server = HubFolderQuestion {
        server: Some(FolderQuestionServer {
            id: "ssh-build-box".into(),
            name: "build-box".into(),
        }),
        ..folder_question("start-3")
    };
    let both = vec![on_server, folder_question("start-2")];
    desktop.publish_folder_questions(&questions, both.clone());
    let _second = attach();
    told(&["folders start-2,start-3@build-box"]);

    // A hub from before servers' questions reads only the computer's own.
    let (questions, on_servers) = crate::folder_questions::by_place(both);
    let sent = serde_json::to_value(wire::FromScreen::FolderQuestions {
        questions,
        on_servers,
    })
    .unwrap();
    let older = sent["questions"].as_array().unwrap();
    assert_eq!(older.len(), 1);
    assert_eq!(older[0]["operation_id"], "start-2");
}

/// A screen that trusts the folder of each answer, and records them.
#[derive(Default)]
struct FolderScreen(Mutex<Vec<(FolderAnswer, AnsweringPhone)>>);

impl Answers for FolderScreen {
    fn serves(&self) -> Vec<String> {
        vec![wire::FOLDER_ANSWER.into()]
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        assert_eq!(serves, wire::FOLDER_ANSWER);
        folder_questions::answer_folder(stream, |answer, phone, _| {
            let mut answered = self.0.lock().unwrap();
            answered.push((answer.clone(), phone.clone()));
            HubFolderAnswerResult::new(FolderAnswerOutcome::Trusted)
        });
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        panic!("no remote box is listed")
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// A phone's answer about a folder reaches the attached screen with the phone
/// it came from. With no screen nothing is trusted, and the phone hears so.
#[test]
fn a_phones_folder_answer_is_answered_by_the_screen() {
    let hub = Hub::hosting();
    let answers = folder_questions::ScreenFolderAnswers::new(Arc::clone(&hub.link));
    let answer = FolderAnswer {
        operation_id: "start-1".into(),
        folder: "/Users/dev/outside".into(),
        provider_id: "claude".into(),
        account: None,
        server: Some("ssh-build-box".into()),
        trust: true,
    };
    let phone = AnsweringPhone {
        device_id: "device-1".into(),
        label: "Phone".into(),
    };
    let answered = || {
        let permission = crate::permission::PhonePermission::always();
        answers.answer(&answer, &phone, &permission)
    };

    assert_eq!(answered().outcome, FolderAnswerOutcome::Refused);

    let screen = Arc::new(FolderScreen::default());
    let (_attachment, _) = hub.attach(screen.clone());
    until("the screen attached", || hub.link.attached());
    assert_eq!(answered().outcome, FolderAnswerOutcome::Trusted);
    assert_eq!(*screen.0.lock().unwrap(), [(answer.clone(), phone.clone())]);
}

/// The person's alert rules go to a hub that takes them, on each change and
/// again on each attachment, and never to a hub that does not.
#[test]
fn each_attachment_that_takes_the_alert_rules_is_told_them() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let (sidebar, offer) = (LayoutState::default(), LaunchOfferState::default());
    let attach = |takes: bool| {
        let (attachment, _) = hub.attach(echoing());
        let attachment = Arc::new(attachment);
        desktop.attaching();
        desktop.attached(
            &attachment,
            &sidebar,
            &offer,
            &KeyAskState::default(),
            &FolderQuestionState::default(),
            takes,
        );
        attachment
    };
    let told = |what: &[&str]| {
        until(&format!("{what:?}"), || hub.recorded.told() == what);
        hub.recorded.take();
    };
    let on = AlertRules {
        agent_messages: true,
    };

    let first = attach(true);
    desktop.publish_alert_rules(on);
    told(&["rules true"]);
    drop(first);
    told(&["left"]);

    let second = attach(true);
    told(&["rules true"]);
    drop(second);
    told(&["left"]);

    let _third = attach(false);
    desktop.publish_alert_rules(AlertRules::default());
    desktop.publish_layout(&sidebar, layout("Work"));
    told(&["layout Work"]);
    // Time for the hub to hear of rules it was never sent.
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        hub.recorded.take().is_empty(),
        "a hub that does not take them"
    );
}

/// The hub names a remote box by its id and asks the screen to reach it, so
/// the layout carries only each box's id and name. Beside it the hub hears how
/// to reach the box once the screen is gone, with no secret and no name of one.
/// So it is while attached, and as a new attachment is told what was published
/// before.
#[test]
fn a_hubs_layout_names_a_remote_box_and_how_to_reach_it_comes_beside() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let (sidebar, offer) = (LayoutState::default(), LaunchOfferState::default());
    let attach = || {
        let (attachment, _) = hub.attach(echoing());
        let attachment = Arc::new(attachment);
        desktop.attaching();
        desktop.attached(
            &attachment,
            &sidebar,
            &offer,
            &KeyAskState::default(),
            &FolderQuestionState::default(),
            false,
        );
        attachment
    };
    let told = |what: &str| {
        until(what, || hub.recorded.told() == [what]);
        hub.recorded.take();
    };
    let mut published = layout("Work");
    published.remote_hosts = vec![
        serde_json::from_value(json!({
            "id": "box-1", "name": "Build box",
            "host": "10.0.0.7", "port": 2222, "user": "builder",
            "auth": "key", "secret_id": "secret-1", "key_path": "/keys/build",
        }))
        .unwrap(),
    ];
    let reached = json!([{
        "id": "box-1", "auth": "key", "host": "10.0.0.7", "port": 2222, "user": "builder",
        "key_path": "/keys/build", "ssh_config_alias": null, "known_hosts_name": null,
        "route_digest": null,
    }]);
    let hub_reaches =
        || serde_json::to_value(std::mem::take(&mut *hub.recorded.reached.lock().unwrap()));
    let only_named = r#"layout Work {"id":"box-1","name":"Build box"}"#;

    let first = attach();
    desktop.publish_layout(&sidebar, published.clone());
    told(only_named);
    assert_eq!(hub_reaches().unwrap(), reached);
    assert_eq!(sidebar.get(), published, "the app keeps all of it");
    drop(first);
    told("left");

    let _second = attach();
    told(only_named);
    assert_eq!(hub_reaches().unwrap(), reached);

    // A hub a phone may pair with only now kept nothing of it until then.
    desktop.publish_layout_again(&sidebar);
    told(only_named);
    assert_eq!(hub_reaches().unwrap(), reached);
}

/// A window that has published nothing has nothing to tell again: an empty
/// sidebar would replace the one the hub kept.
#[test]
fn nothing_is_told_again_before_anything_was_published() {
    let hub = Hub::hosting();
    let desktop = DesktopScreen::default();
    let sidebar = LayoutState::default();
    desktop.publish_layout_again(&sidebar);
    let (attachment, _) = hub.attach(echoing());
    let attachment = Arc::new(attachment);
    desktop.attached(
        &attachment,
        &sidebar,
        &LaunchOfferState::default(),
        &KeyAskState::default(),
        &FolderQuestionState::default(),
        false,
    );
    desktop.publish_layout_again(&sidebar);
    // Time for the hub to hear of something nobody published.
    std::thread::sleep(Duration::from_millis(100));
    assert!(hub.recorded.take().is_empty());
}

/// A window follows one generation and never goes back to one it has left
/// (`terminalWidthStore.ts`), so each attachment, and the time after it, is one.
#[test]
fn widths_belong_to_the_attachment_that_was_told_them() {
    let desktop = DesktopScreen::default();
    let widths = |revision: &str| Snapshot {
        generation: "hub".into(),
        revision: revision.into(),
        observations: Vec::new(),
    };
    assert_eq!(desktop.widths(), None);

    let first = desktop.attaching();
    let told = desktop.widths_are(first, widths("7")).expect("shown");
    assert_eq!(told.revision, "7");
    assert_eq!(desktop.widths(), Some(told.clone()));
    let gone = desktop.detached(first).expect("shown");
    assert!(gone.observations.is_empty());
    assert_ne!(gone.generation, told.generation);

    let second = desktop.attaching();
    let again = desktop.widths_are(second, widths("7")).expect("shown");
    assert_ne!(
        again.generation, told.generation,
        "the same hub, told again"
    );
    assert_eq!(desktop.widths_are(first, widths("8")), None);
    assert_eq!(desktop.detached(first), None, "the older one ended late");
    assert_eq!(desktop.widths(), Some(again));
}

/// The path is under a short alias that the system may clear away.
#[test]
fn a_dial_that_fails_asks_where_the_hub_is_now() {
    let root = tempfile::tempdir().unwrap();
    let (gone, now) = (root.path().join("gone"), root.path().join("now"));
    let _listener = UnixListener::bind(&now).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let address = screen::Address::new(gone.clone(), {
        let (asked, now) = (Arc::clone(&asked), now.clone());
        move || {
            asked.fetch_add(1, Ordering::Relaxed);
            Some(now.clone())
        }
    });
    address.dial().expect("the new path");
    address.dial().expect("the new path again");
    assert_eq!(asked.load(Ordering::Relaxed), 1, "it is remembered");

    assert!(screen::Address::new(gone.clone(), || None).dial().is_err());
    let still_gone = gone.clone();
    let address = screen::Address::new(gone, move || Some(still_gone.clone()));
    assert!(address.dial().is_err(), "it dials once more, not for ever");
}

/// The app after a restart. The older attachment ends as replaced and the
/// newer one is not touched by that, nor by what the older one still says.
#[test]
fn a_newer_screen_replaces_the_older_one() {
    let hub = Hub::hosting();
    let (older, older_end) = hub.attach(echoing());
    let (_newer, newer_end) = hub.attach(echoing());
    assert_eq!(
        older_end.recv_timeout(SOON),
        Ok(Ended::Detached(Detached::Replaced))
    );
    older.publish_layout(layout("Stale"));
    drop(older);

    assert!(hub.ask("status").0.starts_with("status"));
    assert!(hub.link.attached());
    assert!(newer_end.try_recv().is_err());
    assert!(hub.recorded.take().is_empty(), "the desktop never left");
}

#[test]
fn without_a_screen_that_answers_the_kind_the_question_is_undeliverable_at_once() {
    let hub = Hub::hosting();
    let asked = Instant::now();
    assert_eq!(hub.ask("status"), Probe::undeliverable());

    let (widths, _) = channel();
    let (_screen, _) = hub.attach(Arc::new(Answering {
        serves: vec!["another-kind".into()],
        answer: |_: UnixStream| panic!("it does not serve the probe"),
        widths: Mutex::new(widths),
    }));
    assert_eq!(hub.ask("status"), Probe::undeliverable());
    assert!(asked.elapsed() < SOON, "{:?}", asked.elapsed());
}

/// An app newer than this hub serves kinds it never asks for, such as one a
/// later hub adds: it is taken all the same, and answers what this hub asks.
/// The hub keeps the names it is told and asks only those it knows, as it did
/// before `server-messages` (#3203).
#[test]
fn a_screen_that_serves_kinds_this_hub_does_not_know_is_taken_and_asked_the_rest() {
    let hub = Hub::hosting();
    let (widths, _) = channel();
    let (_screen, _) = hub.attach(Arc::new(Answering {
        serves: vec!["a-later-kind".into(), Probe::PREFIX.into()],
        answer: |stream| {
            screen::answer_round_trip(stream, |question, _, _| {
                Probe(question["q"].as_str().unwrap().to_string())
            });
        },
        widths: Mutex::new(widths),
    }));
    assert_eq!(hub.ask("status"), Probe("status".into()));
}

/// Nothing was handed over, so the phone may ask again.
#[test]
fn a_screen_that_does_not_dial_was_not_asked() {
    let hub = Hub::hosting();
    let (_control, greeting) = hub.control("stable", "g-1");
    assert!(matches!(greeting, Greeting::Welcome { .. }));
    assert_eq!(hub.ask("status"), Probe::undeliverable());
}

/// The screen took the question, so it may have acted on it.
#[test]
fn a_screen_that_took_the_question_and_says_nothing_times_out() {
    let hub = Hub::hosting();
    let (silent, held) = channel();
    let held_open = Mutex::new(silent);
    let (screen, _widths) = answering(move |stream| {
        held_open.lock().unwrap().send(stream).unwrap();
    });
    let (_screen, _) = hub.attach(screen);
    let asked = Instant::now();
    assert_eq!(hub.ask("status"), Probe::timed_out());
    assert!(asked.elapsed() >= Duration::from_millis(1_400));
    assert!(asked.elapsed() < Duration::from_secs(3));
    drop(held);
}

/// A screen that sends a byte now and then is as silent as one that sends
/// none: the deadline is the question's, not each read's.
#[test]
fn a_screen_that_trickles_is_not_waited_for() {
    let hub = Hub::hosting();
    let (screen, _widths) = answering(|mut stream| {
        for byte in [0, 0, 1, 0].into_iter().chain(std::iter::repeat(b' ')) {
            if stream.write_all(&[byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let (_screen, _) = hub.attach(screen);
    let asked = Instant::now();
    assert_eq!(hub.ask("status"), Probe::timed_out());
    assert!(asked.elapsed() < Duration::from_secs(3));
}

/// A question that waits on a screen which then goes is answered at once, not
/// at its deadline: when the screen leaves, when the hub closes, and while the
/// hub stops its relay link. Only the last keeps the screen.
#[test]
fn a_waiting_question_is_answered_at_once_when_the_wait_is_pointless() {
    type End = fn(&Hub, Attachment) -> bool;
    let ends: [(&str, End); 3] = [
        ("the screen leaves", |_, screen| {
            drop(screen);
            false
        }),
        ("the hub closes", |hub, screen| {
            hub.link.close();
            std::mem::forget(screen);
            false
        }),
        ("the relay link stops", |hub, screen| {
            drop(hub.link.hold());
            std::mem::forget(screen);
            true
        }),
    ];
    for (name, end, stays) in ends.map(|(name, end)| (name, end, name.contains("relay"))) {
        let hub = Hub::hosting();
        let (took, taken) = channel();
        let took = Mutex::new(took);
        let (screen, _widths) = answering(move |mut stream| {
            let question: Value = frame::read(&mut stream, wire::MAX_REQUEST_BYTES).unwrap();
            took.lock().unwrap().send(question).unwrap();
            // Until the hub closes it.
            let _ = stream.read(&mut [0]);
        });
        let (screen, _) = hub.attach(screen);
        std::thread::scope(|scope| {
            let asked = scope.spawn(|| (hub.ask("status"), Instant::now()));
            taken.recv_timeout(SOON).expect(name);
            let ended = Instant::now();
            assert_eq!(end(&hub, screen), stays);
            let (answer, at) = asked.join().unwrap();
            assert_eq!(answer, Probe::timed_out(), "{name}");
            assert!(at.duration_since(ended) < SOON, "{name}");
        });
        until(name, || hub.link.attached() == stays);
    }
}

/// While the relay link stops, a question asked then is not left waiting
/// either; the next one after it reaches the same screen.
#[test]
fn a_held_link_asks_nothing() {
    let hub = Hub::hosting();
    let (_screen, _) = hub.attach(echoing());
    let held = hub.link.hold();
    let asked = Instant::now();
    assert_eq!(hub.ask("status"), Probe::undeliverable());
    assert!(asked.elapsed() < SOON);
    drop(held);
    assert!(hub.ask("status").0.starts_with("status"));
}

/// A stream for one question holds up no other, and no more than sixteen are
/// open at once.
#[test]
fn questions_do_not_wait_for_each_other() {
    let hub = Hub::hosting();
    let (screen, _widths) = answering(|stream| {
        screen::answer_round_trip(stream, |question, _, _| {
            let question = question["q"].as_str().unwrap().to_string();
            if question == "slow" {
                std::thread::sleep(Duration::from_millis(900));
            }
            Probe(question)
        });
    });
    let (_screen, _) = hub.attach(screen);
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| hub.ask("slow"));
        std::thread::sleep(Duration::from_millis(50));
        let asked = Instant::now();
        assert_eq!(hub.ask("quick"), Probe("quick".into()));
        assert!(asked.elapsed() < SOON);
        assert_eq!(slow.join().unwrap(), Probe("slow".into()));
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let open: Vec<_> = (0..16)
        .map(|_| {
            hub.link
                .open(Probe::PREFIX, deadline, Asks::Reads)
                .expect("a stream")
        })
        .collect();
    assert!(
        hub.link
            .open(Probe::PREFIX, deadline, Asks::Reads)
            .is_none()
    );
    drop(open);
    assert_eq!(hub.ask("again"), Probe("again".into()));
}

/// `count` phones' terminals, each `columns` wide. Their sessions have long
/// names, so a few of them fill what a socket holds.
fn widths_are(hub: &Hub, count: u64, columns: u32) {
    let long = "s".repeat(20_000);
    for id in 0..count {
        let fence = serde_json::from_value(json!({
            "workspace_id": "w", "session_id": format!("{long}-{id}"), "runner_principal": "p",
            "runner_instance": "i", "channel_epoch": "1", "host_instance_id": "h",
            "terminal_epoch": "t",
        }))
        .unwrap();
        let observation = Observation {
            route: Route::local(),
            fence,
            columns,
        };
        hub.widths.update(id, Some(observation));
    }
}

#[test]
fn the_screen_is_told_the_widths_on_attach_and_when_they_change() {
    let hub = Hub::hosting();
    widths_are(&hub, 1, 40);
    let (screen, told) = answering(|_| {});
    let (_screen, _) = hub.attach(screen);
    let first = told.recv_timeout(SOON).expect("the widths on attach");
    assert_eq!(first.observations[0].columns, 40);

    widths_are(&hub, 1, 52);
    let changed = told.recv_timeout(SOON).expect("the change");
    assert_eq!(changed, hub.widths.snapshot());
    assert_eq!(changed.observations[0].columns, 52);
}

/// Widths change with every turn of a phone. A screen that is slow to read
/// them gets the newest, not each.
#[test]
fn widths_never_queue_for_a_slow_screen() {
    let hub = Hub::hosting();
    widths_are(&hub, 50, 1);
    let (mut slow, _) = hub.control("stable", "g-1");
    for columns in 2..6 {
        widths_are(&hub, 50, columns);
    }
    let newest = hub.widths.snapshot();
    let mut told = 0;
    loop {
        let message = frame::read(&mut slow, wire::MAX_CONTROL_BYTES).unwrap();
        told += 1;
        match message {
            wire::ToScreen::TerminalWidths { snapshot } if snapshot == newest => break,
            wire::ToScreen::TerminalWidths { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(told < 10, "{told} messages for 200 changes");
}

/// A screen that stops reading is let go: nothing waits for it, and the next
/// screen can attach.
#[test]
fn a_screen_that_stops_reading_is_let_go() {
    let hub = Hub::hosting_with(Duration::from_millis(300));
    let (_stopped, _) = hub.control("stable", "g-1");
    assert!(hub.link.attached());
    widths_are(&hub, 50, 1);
    until("the silent screen is let go", || !hub.link.attached());
    assert_eq!(hub.recorded.take(), ["left"], "told as it was let go");
}

/// The older screen may still publish before it has read that it was replaced.
/// It is told all the same: an app that only sees its stream close would attach
/// again and take the place back.
#[test]
fn a_replaced_screen_that_still_publishes_is_told_why() {
    let hub = Hub::hosting();
    let (mut older, _) = hub.control("stable", "g-1");
    older.set_read_timeout(Some(SOON)).unwrap();
    // More than the socket holds, so the reason waits behind it.
    widths_are(&hub, 50, 1);
    let (_newer, _) = hub.control("stable", "g-1");
    let published = frame::encode(
        &wire::FromScreen::Layout {
            layout: layout("Stale"),
            box_access: Vec::new(),
        },
        wire::MAX_CONTROL_BYTES,
    )
    .unwrap();
    older.write_all(&published).unwrap();
    // Time for the hub to see that this screen is not the current one.
    std::thread::sleep(Duration::from_millis(200));

    loop {
        match frame::read(&mut older, wire::MAX_CONTROL_BYTES).expect("the reason") {
            wire::ToScreen::Detached { reason } => {
                assert_eq!(reason, Detached::Replaced);
                break;
            }
            wire::ToScreen::TerminalWidths { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(hub.recorded.take().is_empty(), "the stale layout was kept");
}

/// A screen let go while the host is handed its layout: the host hears that
/// it left after the layout, so it keeps nothing the screen observed live.
#[test]
fn a_layout_handed_on_as_the_screen_is_let_go_comes_before_its_leaving() {
    let hub = Hub::hosting();
    let (screen, _) = hub.attach(echoing());
    let (handing_on, resume) = hub.recorded.pause("layout");
    screen.publish_layout(layout("Workspace"));
    handing_on
        .recv_timeout(SOON)
        .expect("the layout is handed on");
    hub.link.set_owner(None);
    let _ = resume.send(());
    until("both", || hub.recorded.told().len() == 2);
    assert_eq!(hub.recorded.take(), ["layout Workspace", "left"]);
}

/// The next owner's screen may publish as soon as the last one is let go.
/// What it publishes comes after the host hears that the last one left, so
/// none of it is dropped for the screen that left.
#[test]
fn the_next_screens_layout_comes_after_the_last_ones_leaving() {
    let hub = Hub::hosting();
    let (_last, _) = hub.attach(echoing());
    let (leaving, resume) = hub.recorded.pause("left");
    let _next = std::thread::scope(|scope| {
        scope.spawn(|| hub.link.set_owner(Some("dev".into())));
        leaving.recv_timeout(SOON).expect("the host is told");
        let (mut next, greeting) = hub.control("dev", "g-1");
        assert!(matches!(greeting, Greeting::Welcome { .. }), "{greeting:?}");
        let published = wire::FromScreen::Layout {
            layout: layout("Dev"),
            box_access: Vec::new(),
        };
        next.write_all(&frame::encode(&published, wire::MAX_CONTROL_BYTES).unwrap())
            .unwrap();
        until("the next screen's layout", || {
            hub.recorded.told().iter().any(|told| told == "layout Dev")
        });
        let _ = resume.send(());
        // Kept open: its own leaving is not this test's.
        next
    });
    assert_eq!(hub.recorded.take(), ["left", "layout Dev"]);
}

/// A refusal and an answer are often the last thing before the stream closes.
#[test]
fn what_was_said_before_the_stream_closed_is_still_read() {
    let (mut peer, stream) = UnixStream::pair().unwrap();
    peer.write_all(b"the answer").unwrap();
    drop(peer);
    let mut stream = UntilStream::new(stream, Instant::now() + SOON);
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    assert_eq!(said, "the answer");
    assert!(stream.write_all(b"too late").is_err());
    assert!(stream.into_unbounded().is_ok());
}

#[test]
fn a_connection_that_says_nothing_is_closed() {
    let hub = Hub::hosting();
    let mut mute = UnixStream::connect(&hub.path).unwrap();
    mute.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let connected = Instant::now();
    assert_eq!(mute.read(&mut [0]).unwrap(), 0);
    assert!(connected.elapsed() >= Duration::from_millis(1_900));
}

/// A question is not asked for a phone that was removed. One that was asked ends as its
/// phone is removed: the hub waits no longer, and the screen sees that it may not write.
#[test]
fn a_question_ends_with_its_permission() {
    use crate::permission::PhonePermission;
    use std::sync::atomic::{AtomicBool, Ordering};
    let hub = Hub::hosting();
    let (asked, was_asked) = channel();
    let (saw, has_seen) = channel();
    let (screen, _widths) = answering(move |stream| {
        let (asked, saw) = (asked.clone(), saw.clone());
        screen::answer_round_trip(stream, move |_, _, permission| {
            asked.send(permission.holds()).unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            while permission.holds() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            saw.send(!permission.holds()).unwrap();
            Probe("too late".into())
        });
    });
    let (_screen, _) = hub.attach(screen);
    let paired = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&paired);
    let permission = PhonePermission::given_while(move || still.load(Ordering::SeqCst));
    let sink = ScreenSink::<Probe>::new(Arc::clone(&hub.link));
    std::thread::scope(|scope| {
        // One the hub would wait for a good while longer.
        let answer = scope.spawn(|| {
            let until = Instant::now() + Duration::from_secs(60);
            let question = |answer_within_ms| {
                let request = json!({ "q": "push" });
                frame::encode(
                    &wire::RoundTripRequest {
                        answer_within_ms,
                        request,
                    },
                    1_024,
                )
            };
            let asks = Asks::Writes(&permission);
            let answer =
                hub.link
                    .ask::<serde_json::Value>(Probe::PREFIX, until, asks, question, 1_024);
            answer.map(|(answer, _)| answer)
        });
        let wait = Duration::from_secs(10);
        assert!(was_asked.recv_timeout(wait).unwrap(), "it may write first");
        paired.store(false, Ordering::SeqCst);
        assert!(has_seen.recv_timeout(wait).unwrap(), "the screen sees it");
        assert_eq!(answer.join().unwrap().unwrap_err(), Unanswered::Lost);
    });
    assert_eq!(
        sink.deliver(json!({ "q": "push" }), &permission),
        Probe::undeliverable()
    );
    assert!(was_asked.try_recv().is_err(), "it is not asked at all");
}

/// The screen dials before it gets the question, which takes a moment. Where the phone
/// was removed in it, the question is not written.
#[test]
fn a_question_is_not_written_once_its_permission_ended() {
    use crate::permission::PhonePermission;
    use std::sync::atomic::{AtomicBool, Ordering};
    let hub = Hub::hosting();
    let (screen, _widths) = answering(|mut stream| {
        let _ = stream.read_to_end(&mut Vec::new());
    });
    let (_screen, _) = hub.attach(screen);
    let paired = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&paired);
    let permission = PhonePermission::given_while(move || still.load(Ordering::SeqCst));
    let until = Instant::now() + Duration::from_secs(5);
    let open = || {
        hub.link
            .open(Probe::PREFIX, until, Asks::Writes(&permission))
    };
    let mut question = open().expect("a stream");
    question.write_all(b"while it is paired").unwrap();
    paired.store(false, Ordering::SeqCst);
    assert!(question.write_all(b"after that").is_err());
    assert!(open().is_none());
}
