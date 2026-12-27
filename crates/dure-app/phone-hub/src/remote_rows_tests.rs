//! A remote box's rows through [`RemoteRows`]: one refresh at a time, a short
//! wait for a box that answered before, and a failure held instead of redialed.
//! The box is scripted: each ask takes the next answer, released when the test
//! says so, and once the script runs out it repeats its last answer.

use super::*;
use crate::host::remote_box_fixtures::{REMOTE_BOX, remote_account, rows_of};
use crate::layout::SshAccess;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Long enough for any refresh the test has released to land.
const PATIENCE: Duration = Duration::from_secs(10);

type Rows = Result<ListedBox, String>;

/// A box whose asks take scripted answers, each one when the test releases it.
#[derive(Default)]
struct Scripted {
    answers: Mutex<VecDeque<(Option<Receiver<()>>, Rows)>>,
    last: Mutex<Option<Rows>>,
    asks: Mutex<usize>,
}

impl Scripted {
    /// The next ask answers `rows` at once.
    fn answers(&self, rows: Rows) {
        self.answers.lock().unwrap().push_back((None, rows));
    }

    /// The next ask answers `rows` when the returned sender is used.
    fn answers_when_released(&self, rows: Rows) -> Sender<()> {
        let (release, released) = channel();
        self.answers
            .lock()
            .unwrap()
            .push_back((Some(released), rows));
        release
    }

    fn asks(&self) -> usize {
        *self.asks.lock().unwrap()
    }

    /// Waits for a refresh started in the background to have asked the box.
    fn asked(&self, times: usize) {
        let until = Instant::now() + PATIENCE;
        while self.asks() < times {
            assert!(
                Instant::now() < until,
                "the box was asked {} times",
                self.asks()
            );
            std::thread::yield_now();
        }
        assert_eq!(self.asks(), times);
    }
}

impl RemoteBoxes for Scripted {
    fn catalog(&self, _: &RemoteHost, _: Duration) -> Rows {
        *self.asks.lock().unwrap() += 1;
        let next = self.answers.lock().unwrap().pop_front();
        let Some((released, rows)) = next else {
            return self
                .last
                .lock()
                .unwrap()
                .clone()
                .expect("a scripted answer");
        };
        if let Some(released) = released {
            released
                .recv_timeout(PATIENCE)
                .expect("the test releases it");
        }
        *self.last.lock().unwrap() = Some(rows.clone());
        rows
    }

    fn gateway(
        &self,
        _: &RemoteHost,
        _: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        Err("no gateway in these tests".to_string().into())
    }
}

fn host() -> RemoteHost {
    RemoteHost {
        id: REMOTE_BOX.to_string(),
        name: "Gate".to_string(),
        ssh: None,
    }
}

fn rows(session_id: &str) -> Rows {
    let mut row = rows_of(REMOTE_BOX).unwrap().remove(0);
    row.session_id = session_id.to_string();
    Ok(vec![row].into())
}

fn rows_named(answer: &Rows) -> Vec<String> {
    answer
        .as_ref()
        .map(|listed| {
            listed
                .rows
                .iter()
                .map(|row| row.session_id.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn remembering(box_: &Arc<Scripted>, timing: Timing) -> RemoteRows {
    RemoteRows::with_timing(Arc::clone(box_) as Arc<dyn RemoteBoxes>, timing)
}

const TIMING: Timing = Timing {
    answer_wait: Duration::from_millis(300),
    failure_hold: Duration::from_secs(60),
    refresh_budget: Duration::from_secs(15),
};

/// Asks until the box answers `expected`, for a refresh released moments ago.
fn until_rows(remote_rows: &RemoteRows, expected: &str) {
    let until = Instant::now() + PATIENCE;
    while rows_named(&remote_rows.catalog(&host(), PATIENCE)) != [expected] {
        assert!(Instant::now() < until, "the box never answered {expected}");
    }
}

#[test]
fn a_box_never_asked_is_waited_on_for_its_answer() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    let release = remote.answers_when_released(rows("first"));
    std::thread::spawn(move || {
        std::thread::sleep(TIMING.answer_wait * 2);
        release.send(()).unwrap();
    });

    assert_eq!(
        rows_named(&remote_rows.catalog(&host(), PATIENCE)),
        ["first"]
    );
    assert_eq!(remote.asks(), 1);
}

/// A slow refresh does not hold the catalog: it gets the box's last rows, and
/// the next catalog after the refresh lands gets the new ones.
#[test]
fn a_slow_refresh_serves_the_last_rows_and_finishes_on_its_own() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    remote.answers(rows("first"));
    assert_eq!(
        rows_named(&remote_rows.catalog(&host(), PATIENCE)),
        ["first"]
    );

    let release = remote.answers_when_released(rows("second"));
    assert_eq!(
        rows_named(&remote_rows.catalog(&host(), PATIENCE)),
        ["first"]
    );
    // A catalog while that refresh is still out joins it rather than asking again.
    assert_eq!(
        rows_named(&remote_rows.catalog(&host(), PATIENCE)),
        ["first"]
    );
    remote.asked(2);

    release.send(()).unwrap();
    until_rows(&remote_rows, "second");
}

/// The account a box's rows were read as stays with them: a catalog served
/// from the last answer, while a refresh is out, names the account those
/// rows were read as, and the next names the one the refresh read (#2247).
#[test]
fn rows_served_from_the_last_answer_keep_the_account_they_were_read_as() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    let read_as = |user: &str| {
        let mut listed = rows("first").unwrap();
        listed.account = Some(dure_hub_protocol::offer::HostMachine {
            user: user.to_string(),
            ..remote_account()
        });
        Ok(listed)
    };
    remote.answers(read_as("dev"));
    let account = |answer: Rows| answer.unwrap().account.map(|account| account.user);
    assert_eq!(
        account(remote_rows.catalog(&host(), PATIENCE)),
        Some("dev".into())
    );

    let release = remote.answers_when_released(read_as("ops"));
    assert_eq!(
        account(remote_rows.catalog(&host(), PATIENCE)),
        Some("dev".into())
    );
    remote.asked(2);
    release.send(()).unwrap();
    let until = Instant::now() + PATIENCE;
    while account(remote_rows.catalog(&host(), PATIENCE)) != Some("ops".into()) {
        assert!(Instant::now() < until, "the refresh's account never came");
    }
}

/// Catalogs that come at once share one ask of the box.
#[test]
fn catalogs_at_once_share_one_ask() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = Arc::new(remembering(&remote, TIMING));
    let release = remote.answers_when_released(rows("first"));
    let started = Arc::new(std::sync::Barrier::new(4));
    let waiters = (0..3)
        .map(|_| {
            let remote_rows = Arc::clone(&remote_rows);
            let started = Arc::clone(&started);
            std::thread::spawn(move || {
                started.wait();
                remote_rows.catalog(&host(), PATIENCE)
            })
        })
        .collect::<Vec<_>>();
    // A box never asked is waited on for all of `PATIENCE`, so a catalog that
    // reaches it before this release joins the one ask.
    started.wait();
    std::thread::sleep(Duration::from_secs(1));
    release.send(()).unwrap();

    for waiter in waiters {
        assert_eq!(rows_named(&waiter.join().unwrap()), ["first"]);
    }
    assert_eq!(remote.asks(), 1);
}

/// A box that failed is answered from that failure for a while, not redialed
/// on every poll.
#[test]
fn a_failure_is_held_instead_of_asked_again() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    remote.answers(Err("the box is asleep".to_string()));

    for _ in 0..3 {
        assert_eq!(
            remote_rows.catalog(&host(), PATIENCE),
            Err("the box is asleep".to_string())
        );
    }
    assert_eq!(remote.asks(), 1);
}

/// Once its hold ends, a failed box is asked again without anyone waiting on
/// it, and its answer serves the catalogs after.
#[test]
fn after_its_hold_a_failed_box_is_asked_again_without_a_wait() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(
        &remote,
        Timing {
            failure_hold: Duration::ZERO,
            ..TIMING
        },
    );
    remote.answers(Err("the box is asleep".to_string()));
    assert!(remote_rows.catalog(&host(), PATIENCE).is_err());

    let release = remote.answers_when_released(rows("back"));
    assert_eq!(
        remote_rows.catalog(&host(), PATIENCE),
        Err("the box is asleep".to_string())
    );
    remote.asked(2);

    release.send(()).unwrap();
    until_rows(&remote_rows, "back");
}

/// A box now reached another way is asked, not read from what it said before.
#[test]
fn a_box_reached_another_way_is_asked_again() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    remote.answers(Err("the box is asleep".to_string()));
    assert!(remote_rows.catalog(&host(), PATIENCE).is_err());

    let moved = RemoteHost {
        ssh: Some(SshAccess {
            host: "gate.tailnet".to_string(),
            port: 22,
            user: "dev".to_string(),
            auth: "key".to_string(),
            secret_id: None,
            key_path: None,
            ssh_config_alias: None,
            known_hosts_name: None,
            route_digest: None,
        }),
        ..host()
    };
    remote.answers(rows("moved"));
    assert_eq!(
        rows_named(&remote_rows.catalog(&moved, PATIENCE)),
        ["moved"]
    );
    assert_eq!(remote.asks(), 2);
}

/// A refresh out past twice its budget is given up on, and the next catalog
/// asks the box again instead of joining it.
#[test]
fn a_refresh_that_never_returns_is_given_up_on() {
    let remote = Arc::new(Scripted::default());
    let budget = Duration::from_millis(50);
    let remote_rows = remembering(
        &remote,
        Timing {
            refresh_budget: budget,
            ..TIMING
        },
    );
    let hung = remote.answers_when_released(rows("late"));
    assert!(remote_rows.catalog(&host(), budget).is_err());
    remote.asked(1);
    std::thread::sleep(budget * 3);

    remote.answers(rows("again"));
    assert_eq!(
        rows_named(&remote_rows.catalog(&host(), PATIENCE)),
        ["again"]
    );
    remote.asked(2);
    hung.send(()).unwrap();
}

/// A paste is named by the rows the box last answered, without asking it
/// again; a box never listed, or a session it did not list, names none.
#[test]
fn a_paste_is_fenced_by_the_rows_the_box_last_answered() {
    let remote = Arc::new(Scripted::default());
    let remote_rows = remembering(&remote, TIMING);
    let target = |session_id: &str| crate::session_file::PasteTarget {
        workspace_id: "workspace".into(),
        session_id: session_id.into(),
        expected_terminal_epoch: "attached-terminal".into(),
    };
    assert_eq!(remote_rows.listed_fence(REMOTE_BOX, &target("first")), None);

    remote.answers(rows("first"));
    until_rows(&remote_rows, "first");
    let asked = remote.asks();
    let fence = remote_rows
        .listed_fence(REMOTE_BOX, &target("first"))
        .unwrap();
    assert_eq!(fence.session_id, "first");
    assert_eq!(fence.terminal_epoch, "attached-terminal");
    assert_eq!(remote_rows.listed_fence(REMOTE_BOX, &target("other")), None);
    assert_eq!(
        remote_rows.listed_fence("elsewhere", &target("first")),
        None
    );
    assert_eq!(remote.asks(), asked);
}
