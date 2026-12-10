//! The task against a scripted app and backend. The script also holds the one
//! rule everything here is for: the app and the backend never host at once.

use super::*;
use crate::app_host::Home;
use std::sync::{Mutex, MutexGuard};
use tokio::sync::Notify;

#[derive(Clone)]
struct World(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    started: Notify,
    /// What a move waits for, when a test wants to be in the middle of one.
    moving: tokio::sync::Semaphore,
}

struct State {
    facts: AppFacts,
    backend: BackendHub,
    /// What happens to the next move. Empty: the backend takes it.
    moves: Vec<Move>,
    in_app_runs: bool,
    /// Whether the note of a move can be written.
    marks: bool,
    started: bool,
    did: Vec<&'static str>,
    published: Vec<HostState>,
    /// The ends of the attachments, oldest first.
    ends: Vec<Option<OnEnd>>,
    attached_to: Vec<String>,
    attachments: usize,
    asked: usize,
    act: Result<(), String>,
}

#[derive(Clone, Copy)]
enum Silence {
    NotYet,
    NoAnswer,
}

impl From<Silence> for BackendHub {
    fn from(silence: Silence) -> Self {
        match silence {
            Silence::NotYet => Self::NotYet,
            Silence::NoAnswer => Self::NoAnswer,
        }
    }
}

/// The app's copies of an identity the backend has taken.
#[derive(Clone, Copy, Debug)]
enum Copies {
    Renamed,
    Left,
}

#[derive(Clone, Copy)]
enum Move {
    Refused,
    /// Refused, although the backend has the hub by then.
    RefusedAfter(Copies),
    /// Refused, and nothing is heard of the backend for a while.
    RefusedInSilence(Silence),
    /// The answer is lost, and the backend has the hub.
    LostAfter,
    /// The answer is lost, and the backend does not have it.
    LostBefore,
    /// The answer is lost, and nothing is heard of the backend for a while.
    LostInSilence(Silence),
}

struct Attached(World);

impl Drop for Attached {
    fn drop(&mut self) {
        self.0.state().attachments -= 1;
    }
}

fn supported(home: Home, generation: &str) -> BackendHub {
    BackendHub::Status(BackendStatus {
        features: vec!["host.v1".into(), "screen.v1".into()],
        home,
        detail: (home == Home::Broken).then(|| "unreadable".into()),
        server_id: (home == Home::Hosted).then(|| "server-1".into()),
        owner_channel: (home == Home::Hosted).then(|| "stable".into()),
        screen: Some(ScreenAddress {
            socket: "/screen.sock".into(),
            generation: generation.into(),
            attached: false,
        }),
    })
}

impl World {
    /// The released app with its hub on, and a backend with `backend`.
    fn new(backend: BackendHub) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                facts: AppFacts {
                    channel: "stable".into(),
                    stable: true,
                    handed_over: false,
                    in_app_on: true,
                    in_app_server_id: Some("server-1".into()),
                },
                backend,
                moves: Vec::new(),
                in_app_runs: false,
                marks: true,
                started: true,
                did: Vec::new(),
                published: Vec::new(),
                ends: Vec::new(),
                attached_to: Vec::new(),
                attachments: 0,
                asked: 0,
                act: Ok(()),
            }),
            started: Notify::new(),
            moving: tokio::sync::Semaphore::new(1),
        }))
    }

    /// The same, after the phones moved to the backend.
    fn handed_over(backend: BackendHub) -> Self {
        let world = Self::new(backend);
        {
            let facts = &mut world.state().facts;
            facts.handed_over = true;
            facts.in_app_on = false;
            facts.in_app_server_id = None;
        }
        world
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }

    fn start(&self) -> HostTask {
        let (task, work) = HostTask::new(self.clone());
        tokio::spawn(work);
        task
    }

    fn did(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.state().did)
    }

    fn now(&self) -> HostState {
        self.state().published.last().cloned().unwrap_or_default()
    }

    /// End the attachment with this number, the first being 0.
    fn end(&self, number: usize, how: Ended) {
        let end = self.state().ends[number].take().expect("ended once");
        end(how);
    }
}

impl State {
    fn backend_hosts(&self) -> bool {
        matches!(&self.backend, BackendHub::Status(status) if status.home == Home::Hosted)
    }

    fn take_the_hub(&mut self) {
        assert!(!self.in_app_runs, "the app still dials this identity");
        let generation = match &self.backend {
            BackendHub::Status(status) => status.screen.clone().unwrap().generation,
            _ => "g-1".into(),
        };
        self.backend = supported(Home::Hosted, &generation);
        self.facts.in_app_on = false;
        self.facts.in_app_server_id = None;
    }
}

impl AppEffects for World {
    type Attachment = Attached;

    async fn startup_settled(&self) {
        while !self.state().started {
            self.0.started.notified().await;
        }
    }

    fn facts(&self) -> AppFacts {
        self.state().facts.clone()
    }

    async fn backend(&self) -> BackendHub {
        // As a request is: something else may run meanwhile.
        tokio::task::yield_now().await;
        let mut state = self.state();
        state.asked += 1;
        state.backend.clone()
    }

    async fn start_in_app(&self) {
        let mut state = self.state();
        assert!(!state.backend_hosts(), "two hosts of one identity");
        assert!(
            !state.facts.handed_over,
            "a second identity after the phones moved"
        );
        if state.facts.in_app_on && !state.in_app_runs {
            state.in_app_runs = true;
            state.did.push("start in app");
        }
    }

    async fn stop_in_app(&self) {
        let mut state = self.state();
        if std::mem::take(&mut state.in_app_runs) {
            state.did.push("stop in app");
        }
    }

    async fn hand_over(&self) -> Result<(), HandOverError> {
        let _moving = self.0.moving.acquire().await.unwrap();
        let mut state = self.state();
        state.did.push("hand over");
        if state.moves.is_empty() {
            state.take_the_hub();
            return Ok(());
        }
        match state.moves.remove(0) {
            Move::Refused => Err(HandOverError::Refused("disk full".into())),
            Move::RefusedAfter(copies) => {
                let before = state.facts.clone();
                state.take_the_hub();
                if let Copies::Left = copies {
                    state.facts = before;
                }
                Err(HandOverError::Refused("disk full".into()))
            }
            Move::RefusedInSilence(silence) => {
                state.backend = silence.into();
                Err(HandOverError::Refused("disk full".into()))
            }
            Move::LostAfter => {
                state.take_the_hub();
                Err(HandOverError::Unknown)
            }
            Move::LostBefore => Err(HandOverError::Unknown),
            Move::LostInSilence(silence) => {
                state.backend = silence.into();
                Err(HandOverError::Unknown)
            }
        }
    }

    fn mark_handed_over(&self) {
        let mut state = self.state();
        if state.marks && !std::mem::replace(&mut state.facts.handed_over, true) {
            state.did.push("mark");
        }
    }

    async fn attach(
        &self,
        screen: &ScreenAddress,
        _: &[String],
        ended: OnEnd,
    ) -> Result<Attached, String> {
        let mut state = self.state();
        state.did.push("attach");
        state.ends.push(Some(ended));
        state.attached_to.push(screen.generation.clone());
        state.attachments += 1;
        assert_eq!(state.attachments, 1, "two attachments at once");
        Ok(Attached(self.clone()))
    }

    async fn act(&self, action: Action) -> Result<(), String> {
        let mut state = self.state();
        state.did.push(match action {
            Action::TurnOnHere => "turn on here",
            Action::StartOver => "start over",
            Action::UseThisAppsBackend => "use this app's backend",
            Action::TryAgain => unreachable!("the task's own"),
        });
        state.act.clone()?;
        state.take_the_hub();
        Ok(())
    }

    fn publish(&self, next: HostState) {
        self.state().published.push(next);
    }
}

/// Let the task do everything it can do now.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

const IN_APP: HostState = HostState {
    route: Route::InApp,
    notice: None,
};
const IN_BACKEND: HostState = HostState {
    route: Route::Backend,
    notice: None,
};

/// The first launch after an update starts beside the old backend. Deciding
/// then would host in the app and hand over a moment later.
#[tokio::test(start_paused = true)]
async fn the_first_decision_waits_for_the_start_up_activation() {
    let world = World::new(BackendHub::Undeclared);
    world.state().started = false;
    let task = world.start();
    task.decide();
    settle().await;
    assert_eq!(world.did(), [""; 0]);
    assert_eq!(world.state().asked, 0);

    world.state().backend = supported(Home::Absent, "g-1");
    world.state().started = true;
    world.0.started.notify_one();
    settle().await;
    assert_eq!(world.did(), ["hand over", "mark", "attach"]);
    assert_eq!(world.now(), IN_BACKEND);
}

#[tokio::test(start_paused = true)]
async fn the_app_hosts_beside_a_backend_that_cannot() {
    let world = World::new(BackendHub::Undeclared);
    let task = world.start();
    settle().await;
    task.decide();
    settle().await;
    assert_eq!(world.did(), ["start in app"]);
    assert_eq!(world.now(), IN_APP);
}

/// Every main window that opens asks, and so do the end of a recovery and a
/// retry. Together they make one decision; one that comes during it makes one
/// more, because it may know something the first did not.
#[tokio::test(start_paused = true)]
async fn triggers_at_once_make_one_decision() {
    let world = World::new(BackendHub::Undeclared);
    let task = world.start();
    settle().await;
    let before = world.state().asked;
    for _ in 0..5 {
        task.decide();
    }
    settle().await;
    assert_eq!(world.state().asked, before + 1);
}

/// The hub in the app is gone before the backend dials, and the fact is
/// written before anything else can decide.
#[tokio::test(start_paused = true)]
async fn a_hub_moves_in_order() {
    let world = World::new(BackendHub::Undeclared);
    let task = world.start();
    settle().await;
    assert_eq!(world.did(), ["start in app"]);

    world.state().backend = supported(Home::Absent, "g-1");
    task.decide();
    settle().await;
    assert_eq!(world.did(), ["stop in app", "hand over", "mark", "attach"]);
    let routes: Vec<_> = world.state().published.iter().map(|s| s.route).collect();
    assert_eq!(routes, [Route::Moving, Route::Backend]);
    assert_eq!(world.state().attached_to, ["g-1"]);
}

/// A lost answer says nothing. What the backend says next does, and until it
/// says something nobody may host.
#[tokio::test(start_paused = true)]
async fn a_lost_answer_is_settled_by_what_the_backend_says() {
    let moved = World::new(supported(Home::Absent, "g-1"));
    moved.state().moves = vec![Move::LostAfter];
    let _task = moved.start();
    settle().await;
    assert_eq!(moved.did(), ["hand over", "mark", "attach"]);

    let stayed = World::new(supported(Home::Absent, "g-1"));
    stayed.state().moves = vec![Move::LostBefore];
    let task = stayed.start();
    settle().await;
    assert_eq!(stayed.did(), ["hand over", "start in app"]);
    assert_eq!(stayed.now(), IN_APP);
    task.decide();
    settle().await;
    assert_eq!(
        stayed.did(),
        ["stop in app", "hand over", "mark", "attach"],
        "nothing refused it, so it is tried again"
    );

    for silence in [Silence::NotYet, Silence::NoAnswer] {
        let silent = World::new(supported(Home::Absent, "g-1"));
        silent.state().moves = vec![Move::LostInSilence(silence)];
        let _task = silent.start();
        settle().await;
        assert_eq!(silent.did(), ["hand over"]);
        assert_eq!(silent.now().route, Route::Moving);
        silent.state().take_the_hub();
        tokio::time::sleep(FIRST_REST).await;
        settle().await;
        assert_eq!(silent.did(), ["mark", "attach"]);
    }
}

/// A backend that did not start leaves the phones where they are, and takes
/// them once it is there.
#[tokio::test(start_paused = true)]
async fn the_app_hosts_while_no_backend_answers() {
    let world = World::new(BackendHub::NoAnswer);
    let _task = world.start();
    settle().await;
    assert_eq!(world.did(), ["start in app"]);
    assert_eq!(world.now(), IN_APP);

    world.state().backend = supported(Home::Absent, "g-1");
    tokio::time::sleep(FIRST_REST).await;
    settle().await;
    assert_eq!(world.did(), ["stop in app", "hand over", "mark", "attach"]);
}

/// A backend that refused is not asked again on every trigger: each try takes
/// the phones away for a moment. The person can ask, and another backend may
/// take it.
#[tokio::test(start_paused = true)]
async fn a_refused_move_waits_for_the_person_or_another_backend() {
    let world = World::new(supported(Home::Absent, "g-1"));
    world.state().moves = vec![Move::Refused, Move::Refused];
    let task = world.start();
    settle().await;
    assert_eq!(world.did(), ["hand over", "start in app"]);
    let failed = HostState {
        route: Route::InApp,
        notice: Some(Notice::HandoverFailed {
            reason: "disk full".into(),
        }),
    };
    assert_eq!(world.now(), failed);
    for _ in 0..3 {
        task.decide();
        settle().await;
    }
    assert_eq!(world.did(), [""; 0]);
    assert_eq!(world.now(), failed);

    task.act(Action::TryAgain).await.unwrap();
    assert_eq!(world.did(), ["stop in app", "hand over", "start in app"]);
    assert_eq!(world.now(), failed);

    world.state().backend = supported(Home::Absent, "g-2");
    task.decide();
    settle().await;
    assert_eq!(world.did(), ["stop in app", "hand over", "mark", "attach"]);
    assert_eq!(world.now(), IN_BACKEND);
}

/// The backend may refuse after it took the identity: the last thing it writes
/// fails. What it says next settles that too. The app would host an identity the
/// backend hosts, or pair a phone with a second one.
#[tokio::test(start_paused = true)]
async fn a_refusal_after_the_move_is_settled_by_what_the_backend_says() {
    for copies in [Copies::Renamed, Copies::Left] {
        let world = World::new(supported(Home::Absent, "g-1"));
        world.state().moves = vec![Move::RefusedAfter(copies)];
        let _task = world.start();
        settle().await;
        assert_eq!(world.did(), ["hand over", "mark", "attach"], "{copies:?}");
        assert_eq!(world.now(), IN_BACKEND);
    }

    for silence in [Silence::NotYet, Silence::NoAnswer] {
        let world = World::new(supported(Home::Absent, "g-1"));
        world.state().moves = vec![Move::RefusedInSilence(silence)];
        let _task = world.start();
        settle().await;
        assert_eq!(world.did(), ["hand over"]);
        assert_eq!(world.now().route, Route::Moving, "nobody knows who has it");

        world.state().backend = supported(Home::Absent, "g-1");
        tokio::time::sleep(FIRST_REST).await;
        settle().await;
        assert_eq!(world.did(), ["start in app"], "and it is not asked again");
        assert_eq!(
            world.now().notice,
            Some(Notice::HandoverFailed {
                reason: "disk full".into()
            })
        );
    }
}

/// Once the phones moved, no answer of a backend brings a hub back into the
/// app: the script fails on it.
#[tokio::test(start_paused = true)]
async fn nothing_is_hosted_in_the_app_after_the_move() {
    let world = World::handed_over(BackendHub::Undeclared);
    let task = world.start();
    settle().await;
    assert_eq!(
        world.now(),
        HostState {
            route: Route::Backend,
            notice: Some(Notice::BackendUnsupported),
        }
    );
    for home in [Home::Absent, Home::Copied, Home::Broken, Home::Unknown] {
        world.state().backend = supported(home, "g-1");
        task.decide();
        settle().await;
        assert_eq!(world.now().route, Route::Backend, "{home:?}");
    }
    assert_eq!(world.did(), [""; 0]);
}

/// The app starts while its backend is still starting, or is down. Its phones
/// are the backend's from the first moment: a pairing or an alert that went to
/// the app would find no phone there and mint a second identity.
#[tokio::test(start_paused = true)]
async fn phones_that_moved_are_never_the_apps_while_the_backend_is_silent() {
    for silent in [BackendHub::NotYet, BackendHub::NoAnswer] {
        let world = World::handed_over(silent);
        world.state().started = false;
        let task = world.start();
        settle().await;
        assert_eq!(
            world.now(),
            IN_BACKEND,
            "an alert before the first decision"
        );

        world.state().started = true;
        world.0.started.notify_one();
        let route = task.inside(|route| async move { Ok(route) }).await;
        assert_eq!(route, Ok(Route::Backend));
    }
}

/// The disk may be full when the move is noted. This app remembers it all the
/// same.
#[tokio::test(start_paused = true)]
async fn a_move_that_could_not_be_noted_still_holds() {
    let world = World::new(supported(Home::Hosted, "g-1"));
    world.state().marks = false;
    world.state().facts.in_app_on = false;
    let task = world.start();
    settle().await;
    assert_eq!(world.did(), ["attach"]);
    assert!(!world.state().facts.handed_over);

    world.state().backend = BackendHub::Undeclared;
    task.decide();
    settle().await;
    assert_eq!(
        world.now().notice,
        Some(Notice::BackendUnsupported),
        "the app took its phones back"
    );
}

/// The backend was replaced: its stream closed, and the new one hosts after a
/// moment.
#[tokio::test(start_paused = true)]
async fn the_app_attaches_to_the_backend_that_comes_after() {
    let world = World::handed_over(supported(Home::Hosted, "g-1"));
    let _task = world.start();
    settle().await;
    assert_eq!(world.did(), ["attach"]);

    world.state().backend = BackendHub::NotYet;
    world.end(0, Ended::Closed);
    settle().await;
    assert_eq!(world.did(), [""; 0]);
    world.state().backend = supported(Home::Hosted, "g-2");
    tokio::time::sleep(FIRST_REST).await;
    settle().await;
    assert_eq!(world.did(), ["attach"]);
    assert_eq!(world.state().attached_to, ["g-1", "g-2"]);
}

/// The hub tells an older attachment that it was replaced, possibly by this
/// app's own newer one. That end changes nothing.
#[tokio::test(start_paused = true)]
async fn the_end_of_an_older_attachment_is_ignored() {
    let world = World::handed_over(supported(Home::Hosted, "g-1"));
    let task = world.start();
    settle().await;
    world.end(0, Ended::Closed);
    settle().await;
    assert_eq!(world.did(), ["attach", "attach"]);

    let asked = world.state().asked;
    task.messages
        .send(Message::Ended(1, Ended::Detached(Detached::Replaced)))
        .unwrap();
    settle().await;
    assert_eq!(world.state().attachments, 1, "the newer one was let go");
    assert_eq!(world.state().asked, asked);
    assert_eq!(world.did(), [""; 0]);
}

/// Another app of this channel took the place. Taking it back at once would
/// have the two replace each other forever.
#[tokio::test(start_paused = true)]
async fn a_replaced_app_attaches_again_only_when_the_place_is_free() {
    let world = World::handed_over(supported(Home::Hosted, "g-1"));
    let _task = world.start();
    settle().await;
    let taken = |taken: bool| {
        if let BackendHub::Status(status) = &mut world.state().backend {
            status.screen.as_mut().unwrap().attached = taken;
        }
    };
    taken(true);
    world.end(0, Ended::Detached(Detached::Replaced));
    tokio::time::sleep(LONGEST_REST * 3).await;
    settle().await;
    assert_eq!(world.did(), ["attach"], "only the first");
    assert_eq!(world.now(), IN_BACKEND);

    taken(false);
    tokio::time::sleep(LONGEST_REST).await;
    settle().await;
    assert_eq!(world.did(), ["attach"]);
}

/// A backend that does not host yet is asked at 1, 2, 4, 8, 16 and then every
/// 30 seconds, and from 1 again the next time.
#[tokio::test(start_paused = true)]
async fn a_silent_backend_is_asked_less_and_less_often() {
    let world = World::handed_over(BackendHub::NotYet);
    let _task = world.start();
    settle().await;
    let start = Instant::now();
    let mut asked_at = Vec::new();
    let mut seen = world.state().asked;
    while asked_at.len() < 7 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        settle().await;
        let asked = world.state().asked;
        if asked > seen {
            seen = asked;
            asked_at.push(start.elapsed().as_secs());
        }
    }
    assert_eq!(asked_at, [1, 3, 7, 15, 31, 61, 91]);
    world.state().backend = supported(Home::Hosted, "g-1");
    tokio::time::sleep(LONGEST_REST).await;
    settle().await;
    assert_eq!(world.did(), ["attach"]);
    world.state().backend = BackendHub::NotYet;
    world.end(0, Ended::Closed);
    settle().await;
    world.state().backend = supported(Home::Hosted, "g-2");
    tokio::time::sleep(FIRST_REST).await;
    settle().await;
    assert_eq!(world.did(), ["attach"]);
}

/// Pairing, revoking and the device list run between decisions with the route
/// of that moment. One that comes during a move waits for its end.
#[tokio::test(start_paused = true)]
async fn what_runs_inside_lands_before_a_move_or_after_it() {
    let world = World::new(BackendHub::Undeclared);
    let task = world.start();
    let route = |task: HostTask| async move { task.inside(|route| async move { Ok(route) }).await };
    assert_eq!(route(task.clone()).await, Ok(Route::InApp));

    let held = world.0.moving.acquire().await.unwrap();
    world.state().backend = supported(Home::Absent, "g-1");
    task.decide();
    settle().await;
    assert_eq!(world.now().route, Route::Moving);
    let during = tokio::spawn(route(task.clone()));
    settle().await;
    assert!(!during.is_finished(), "it ran in the middle of the move");
    drop(held);
    assert_eq!(during.await.unwrap(), Ok(Route::Backend));
    assert_eq!(
        task.inside::<(), _>(|_| async { Err("no phone".into()) })
            .await,
        Err("no phone".into())
    );
}

/// A hub that was never on is turned on by the first pairing, at the backend,
/// and the app then attaches.
#[tokio::test(start_paused = true)]
async fn the_first_pairing_turns_on_the_backends_hub() {
    let world = World::new(supported(Home::Absent, "g-1"));
    {
        let facts = &mut world.state().facts;
        facts.in_app_on = false;
        facts.in_app_server_id = None;
    }
    let task = world.start();
    settle().await;
    assert_eq!(world.did(), [""; 0]);
    assert_eq!(world.now(), IN_BACKEND);

    let paired = world.clone();
    task.inside(move |route| async move {
        assert_eq!(route, Route::Backend);
        paired.state().take_the_hub();
        Ok(())
    })
    .await
    .unwrap();
    settle().await;
    assert_eq!(world.did(), ["mark", "attach"]);
}

/// Each notice has one way out, which works once and only for the notice that
/// is shown. One that fails keeps its notice.
#[tokio::test(start_paused = true)]
async fn a_notice_is_left_by_its_own_action_only() {
    for (backend, action, did) in [
        (
            supported(Home::Copied, "g-1"),
            Action::TurnOnHere,
            "turn on here",
        ),
        (
            supported(Home::Broken, "g-1"),
            Action::StartOver,
            "start over",
        ),
        (
            BackendHub::Undeclared,
            Action::UseThisAppsBackend,
            "use this app's backend",
        ),
    ] {
        let world = World::handed_over(backend);
        let task = world.start();
        settle().await;
        let shown = world.now();
        assert_eq!(shown.notice.as_ref().map(Notice::action), Some(action));
        for other in [
            Action::TurnOnHere,
            Action::StartOver,
            Action::UseThisAppsBackend,
            Action::TryAgain,
        ] {
            if other != action {
                task.act(other).await.unwrap();
            }
        }
        assert_eq!(world.did(), [""; 0], "{action:?}");

        world.state().act = Err("no".into());
        assert_eq!(task.act(action).await, Err("no".into()));
        assert_eq!(world.now(), shown);
        world.state().act = Ok(());
        world.did();
        task.act(action).await.unwrap();
        assert_eq!(world.did(), [did, "attach"]);
        assert_eq!(world.now(), IN_BACKEND);
        task.act(action).await.unwrap();
        assert_eq!(world.did(), [""; 0], "a second press");
    }
}

/// The home was put right on disk before the press, so the backend refuses to
/// start over. The person sees their phones back, not the refusal.
#[tokio::test(start_paused = true)]
async fn an_action_that_came_too_late_is_no_failure() {
    let world = World::handed_over(supported(Home::Broken, "g-1"));
    let task = world.start();
    settle().await;
    assert_eq!(
        world.now().notice.map(|notice| notice.action()),
        Some(Action::StartOver)
    );
    world.state().backend = supported(Home::Hosted, "g-1");
    world.state().act = Err("phone_hub_home_not_broken".into());
    assert_eq!(task.act(Action::StartOver).await, Ok(()));
    assert_eq!(world.did(), ["start over", "attach"]);
    assert_eq!(world.now(), IN_BACKEND);
}
