//! The kinds only the screen answers, from a phone through the hub and the
//! screen link to a screen and back (#1246): every kind in its own codec, and
//! a kind nobody answers.

use super::ScreenKind;
use super::hub::{HubLink, Published};
use super::screen::{self, Answers, Attachment, Dial};
use crate::alerts::AlertRules;
use crate::host::ListedBox;
use crate::layout::SidebarLayout;
use crate::roundtrip::RoundTrip;
use crate::start_agent::LaunchOfferState;
use crate::terminal_width::{Snapshot, TerminalWidths};
use crate::test_hub::TestHub;
use dure_hub_protocol::agent_setting::{AgentSetting, HubAgentSettingResult};
use dure_hub_protocol::hello::{GitStatusWant, HubRequest};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::session_account::HubSessionAccountResult;
use dure_hub_protocol::start_agent::HubStartAgentResult;
use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
use serde_json::Value;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A host that keeps nothing the screen publishes: these tests ask questions.
struct Nothing;

impl Published for Nothing {
    fn layout(&self, _: SidebarLayout, _: Vec<crate::box_access::BoxAccess>) {}
    fn launch_offer(&self, _: HubLaunchOffer) {}
    fn alert_rules(&self, _: AlertRules) {}
    fn ssh_key_asks(&self, _: Vec<dure_hub_protocol::ssh_key_ask::HubSshKeyAsk>) {}
    fn folder_questions(&self, _: Vec<dure_hub_protocol::folder_question::HubFolderQuestion>) {}
    fn screen_left(&self) {}
}

/// A hub whose home belongs to `stable`, its link behind a real socket, and
/// a phone's way to it.
struct Linked {
    link: Arc<HubLink>,
    path: PathBuf,
    phone: TestHub,
    _root: tempfile::TempDir,
}

impl Linked {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("screen.sock");
        let link = HubLink::new(
            "g-1".into(),
            Arc::new(Nothing),
            Arc::new(TerminalWidths::default()),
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
        let phone = TestHub::start({
            let link = Arc::clone(&link);
            move |services| {
                services.asking_screen(
                    &link,
                    Arc::new(LaunchOfferState::default()),
                    Arc::default(),
                    Arc::default(),
                )
            }
        });
        Self {
            link,
            path,
            phone,
            _root: root,
        }
    }

    fn attach(&self, screen: Screen) -> Attachment {
        screen::attach(
            Arc::new(Path(self.path.clone())),
            "stable",
            "g-1",
            Arc::new(screen),
            |_| {},
        )
        .expect("the hub takes its owner's screen")
    }
}

struct Path(PathBuf);

impl Dial for Path {
    fn dial(&self) -> io::Result<UnixStream> {
        UnixStream::connect(&self.0)
    }
}

/// What a screen was asked: the kind, the question as the main window gets
/// it, and the time it had.
type Asked = (String, Value, Duration);

/// How a test's screen answers one question of the kind it is named.
type Answer = Box<dyn Fn(&str, UnixStream) + Send + Sync>;

/// A screen that answers the kinds it serves.
struct Screen {
    serves: Vec<String>,
    answer: Answer,
}

impl Answers for Screen {
    fn serves(&self) -> Vec<String> {
        self.serves.clone()
    }

    fn answer(&self, serves: &str, stream: UnixStream) {
        (self.answer)(serves, stream);
    }

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        panic!("no test of a round trip lists a remote box")
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// Answer one question of kind `T` with `answer`, telling `asked` what came.
fn reply<T: ScreenKind>(stream: UnixStream, asked: &Sender<Asked>, answer: T) {
    screen::answer_round_trip::<T>(stream, |question, within, _| {
        let _ = asked.send((T::PREFIX.to_string(), question, within));
        answer
    });
}

/// What the screen answers each kind with, all of them telling apart.
fn git_status() -> HubGitStatusResult {
    HubGitStatusResult::refused("the change list, from the screen")
}
fn file_diff() -> HubFileDiffResult {
    HubFileDiffResult::refused("src/main.rs", "the patch, from the screen")
}
fn start_agent() -> HubStartAgentResult {
    HubStartAgentResult::started("agent-1", Some("session-1".into()))
}
fn session_account() -> HubSessionAccountResult {
    HubSessionAccountResult::refused("the accounts, from the screen", "account_missing")
}
fn agent_setting() -> HubAgentSettingResult {
    HubAgentSettingResult::applied()
}

/// A screen that serves every kind and answers each with the one above.
fn answering_every_kind() -> (Screen, Receiver<Asked>) {
    let (asked, told) = channel();
    let asked = Mutex::new(asked);
    let screen = Screen {
        serves: [
            HubGitStatusResult::PREFIX,
            HubFileDiffResult::PREFIX,
            HubStartAgentResult::PREFIX,
            HubSessionAccountResult::PREFIX,
            HubAgentSettingResult::PREFIX,
        ]
        .map(String::from)
        .to_vec(),
        answer: Box::new(move |serves, stream| {
            let asked = asked.lock().unwrap().clone();
            match serves {
                kind if kind == HubGitStatusResult::PREFIX => reply(stream, &asked, git_status()),
                kind if kind == HubFileDiffResult::PREFIX => reply(stream, &asked, file_diff()),
                kind if kind == HubStartAgentResult::PREFIX => reply(stream, &asked, start_agent()),
                kind if kind == HubSessionAccountResult::PREFIX => {
                    reply(stream, &asked, session_account());
                }
                kind if kind == HubAgentSettingResult::PREFIX => {
                    reply(stream, &asked, agent_setting());
                }
                other => panic!("the hub asked for {other}"),
            }
        }),
    };
    (screen, told)
}

fn ask_git_status(phone: &TestHub) -> HubGitStatusResult {
    dure_hub_protocol::git_status::read(&mut phone.ask(HubRequest::GitStatus {
        session_id: "session-1".into(),
        want: GitStatusWant::Changes,
    }))
    .unwrap()
}

fn ask_file_diff(phone: &TestHub) -> HubFileDiffResult {
    dure_hub_protocol::file_diff::read(&mut phone.ask(HubRequest::FileDiff {
        session_id: "session-1".into(),
        path: "src/main.rs".into(),
        commit: None,
    }))
    .unwrap()
}

fn start_an_agent(phone: &TestHub) -> HubStartAgentResult {
    dure_hub_protocol::start_agent::read(&mut phone.ask(HubRequest::StartAgent {
        target_id: "space-1".into(),
        kind_id: "claude".into(),
        action_id: "press-1".into(),
        use_worktree: true,
        branch: None,
    }))
    .unwrap()
}

fn ask_accounts(phone: &TestHub) -> HubSessionAccountResult {
    dure_hub_protocol::session_account::read(&mut phone.ask(HubRequest::SessionAccountsV1 {
        session_id: "session-1".into(),
    }))
    .unwrap()
}

fn mute_an_agent(phone: &TestHub) -> HubAgentSettingResult {
    dure_hub_protocol::agent_setting::read(&mut phone.ask(HubRequest::SetAgentSettingV1 {
        agent_id: "agent-1".into(),
        setting: AgentSetting::NotificationsMuted { muted: true },
    }))
    .unwrap()
}

/// The question the screen got, checked for its kind and its time: what is
/// left of the kind's deadline once the hub had the stream.
fn question(told: &Receiver<Asked>, kind: &str, deadline: Duration) -> Value {
    let (asked, question, within) = told.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(asked, kind);
    assert!(
        within <= deadline && within + Duration::from_secs(3) > deadline,
        "{kind} had {within:?} of {deadline:?}"
    );
    question
}

/// Each kind reaches the screen as the JSON its main window gets today, with
/// the time the hub has left, and the screen's answer reaches the phone in
/// the kind's own codec.
#[test]
fn every_kind_only_the_screen_answers_reaches_it_and_comes_back() {
    let linked = Linked::new();
    let (screen, told) = answering_every_kind();
    let _attachment = linked.attach(screen);
    let phone = &linked.phone;

    assert_eq!(ask_git_status(phone), git_status());
    let asked = question(
        &told,
        HubGitStatusResult::PREFIX,
        HubGitStatusResult::DEADLINE,
    );
    assert_eq!(asked["session_id"], "session-1");
    assert_eq!(asked["intent"], "read");

    assert_eq!(ask_file_diff(phone), file_diff());
    let asked = question(
        &told,
        HubFileDiffResult::PREFIX,
        HubFileDiffResult::DEADLINE,
    );
    assert_eq!(asked["path"], "src/main.rs");

    assert_eq!(start_an_agent(phone), start_agent());
    let asked = question(
        &told,
        HubStartAgentResult::PREFIX,
        HubStartAgentResult::DEADLINE,
    );
    assert_eq!(asked["action_id"], "press-1");

    assert_eq!(ask_accounts(phone), session_account());
    let asked = question(
        &told,
        HubSessionAccountResult::PREFIX,
        HubSessionAccountResult::DEADLINE,
    );
    assert_eq!(asked["session_id"], "session-1");

    assert_eq!(mute_an_agent(phone), agent_setting());
    let asked = question(
        &told,
        HubAgentSettingResult::PREFIX,
        HubAgentSettingResult::DEADLINE,
    );
    assert_eq!(asked["agent_id"], "agent-1");
}

/// A 10 MiB picture pasted into a server's terminal crosses on a stream of
/// its own: a change list asked while the screen still holds it is answered
/// first.
#[test]
fn a_servers_paste_does_not_hold_up_a_change_list_asked_meanwhile() {
    use super::remote_boxes::{ScreenBoxes, answer_paste};
    use crate::host::RemoteBoxes as _;
    use dure_hub_protocol::prompt_image::PromptImageHeader;
    use dure_hub_protocol::session_file::SessionFileResult;
    let linked = Linked::new();
    let (picture_came, came) = channel();
    let (release, released) = channel::<()>();
    let released = Mutex::new(released);
    let picture_came = Mutex::new(picture_came);
    let _attachment = linked.attach(Screen {
        serves: vec![
            HubGitStatusResult::PREFIX.into(),
            super::wire::REMOTE_PASTE.into(),
        ],
        answer: Box::new(move |serves, stream| {
            if serves == HubGitStatusResult::PREFIX {
                screen::answer_round_trip(stream, |_, _, _| git_status());
                return;
            }
            answer_paste(stream, |_, _, _, picture, _, _| {
                picture_came.lock().unwrap().send(picture.len()).unwrap();
                released
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                SessionFileResult::Saved {
                    path: "/tmp/pasted.png".into(),
                }
            });
        }),
    });
    let boxes = ScreenBoxes::new(Arc::clone(&linked.link));
    let mut picture = dure_hub_protocol::prompt_image::test_pictures::png(640, 480);
    picture.resize(10 * 1024 * 1024, 0);
    let host = crate::layout::RemoteHost {
        id: "gate".into(),
        name: "Gate".into(),
        ssh: None,
    };
    let target = crate::session_file::PasteTarget {
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        expected_terminal_epoch: "terminal".into(),
    };
    let image = PromptImageHeader {
        media_type: "image/png".into(),
        bytes: picture.len() as u64,
    };
    let pasted = std::thread::scope(|scope| {
        let pasting = scope.spawn(|| {
            let until = Instant::now() + crate::roundtrip::ROUND_TRIP_DEADLINE;
            boxes.paste(
                &host,
                &target,
                &image,
                &picture,
                until,
                &crate::permission::PhonePermission::always(),
            )
        });
        assert_eq!(
            came.recv_timeout(Duration::from_secs(10)).unwrap(),
            picture.len(),
            "the screen got the whole picture"
        );
        let started = Instant::now();
        assert_eq!(ask_git_status(&linked.phone), git_status());
        assert!(started.elapsed() < Duration::from_secs(5));
        release.send(()).unwrap();
        pasting.join().unwrap()
    });
    assert_eq!(
        pasted,
        SessionFileResult::Saved {
            path: "/tmp/pasted.png".into()
        }
    );
}

/// A kind the screen does not answer is answered by the hub, at once: the
/// question was never handed over.
#[test]
fn a_kind_the_screen_does_not_answer_is_undeliverable_at_once() {
    let linked = Linked::new();
    let _attachment = linked.attach(Screen {
        serves: vec![HubGitStatusResult::PREFIX.into()],
        answer: Box::new(|_, stream| screen::answer_round_trip(stream, |_, _, _| git_status())),
    });
    let started = Instant::now();
    assert_eq!(
        ask_file_diff(&linked.phone),
        HubFileDiffResult::undeliverable()
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(ask_git_status(&linked.phone), git_status());
}

/// With no screen attached, every kind is answered by the hub, at once.
#[test]
fn with_no_screen_every_kind_is_undeliverable_at_once() {
    let linked = Linked::new();
    assert!(!linked.link.attached());
    let phone = &linked.phone;
    let started = Instant::now();
    assert_eq!(ask_git_status(phone), HubGitStatusResult::undeliverable());
    assert_eq!(ask_file_diff(phone), HubFileDiffResult::undeliverable());
    assert_eq!(start_an_agent(phone), HubStartAgentResult::undeliverable());
    assert_eq!(
        ask_accounts(phone),
        HubSessionAccountResult::undeliverable()
    );
    assert_eq!(mute_an_agent(phone), HubAgentSettingResult::undeliverable());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}
