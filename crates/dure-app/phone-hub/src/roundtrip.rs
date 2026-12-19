//! 폰이 물어본 것을, 답할 수 있는 유일한 곳까지 나르고 결과를 기다리는 표.
//!
//! # 왜 하나인가
//!
//! 이 왕복이 두 번째로 필요해졌을 때(인박스 답, 그리고 변경 파일 조회) 표를 한
//! 벌 더 만드는 길이 있었다. 그러면 마감·이름 짓기·늦게 온 답을 버리는 규칙이
//! 두 곳에 생기고, 그 셋은 전부 **틀렸을 때 조용한** 규칙이다 — 이름이 겹치면
//! 한 폰의 답이 다른 폰의 질문에 붙고, 그 사실은 어느 화면에도 나타나지 않는다.
//!
//! 그래서 규칙은 여기 한 벌이고, 종류별로 다른 것은 마감을 넘겼을 때 무엇을
//! 돌려주는가뿐이다.

use crate::permission::PhonePermission;
use dure_hub_protocol::hello::CLIENT_READ_TIMEOUT;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

/// What the hub keeps back from the phone's wait. After the deadline the
/// answer still has to be written and cross the relay before the phone's
/// socket gives up on it.
const ANSWER_HEADROOM: Duration = Duration::from_secs(4);

/// The longest any kind waits for the screen, and the wait of a kind that
/// sets nothing shorter.
///
/// It sits under the phone's read timeout, so a screen that never answers
/// reaches the person as this kind's `timed_out` rather than as the phone
/// giving up on the connection first (#888). Past it the trip fails rather
/// than waiting on: a phone whose button stays grey reads as a frozen app.
pub const ROUND_TRIP_DEADLINE: Duration = CLIENT_READ_TIMEOUT.saturating_sub(ANSWER_HEADROOM);

/// 한 종류의 왕복이 자기에 대해 아는 것.
///
/// 이름 앞에 붙는 말과, 마감을 넘겼을 때 사람에게 하는 말. 둘 다 종류마다 달라야
/// 한다 — 이름 공간이 겹치면 한 폰의 답이 다른 폰의 질문에 붙고, "답하지
/// 않았습니다" 와 "읽지 못했습니다" 는 사용자에게 다른 조치를 뜻한다.
///
/// 접두사를 타입에 두는 것이 값으로 받는 것보다 낫다: 표를 만드는 자리가
/// 늘어나도 같은 종류는 언제나 같은 이름 공간에 남는다.
pub trait RoundTrip: Sized {
    const PREFIX: &'static str;

    /// 화면이 듣는 이름. 종류마다 하나다.
    const EVENT: &'static str;

    /// How long the hub waits for the screen. A kind the screen answers at
    /// once sets a shorter one; none may set a longer one than
    /// [`ROUND_TRIP_DEADLINE`], which [`PendingRoundTrips::ask`] checks when
    /// the kind is compiled.
    const DEADLINE: Duration = ROUND_TRIP_DEADLINE;

    fn timed_out() -> Self;

    /// 화면에 닿지도 못했을 때.
    ///
    /// 마감을 넘긴 것과 다른 사실이다 — 이쪽은 기다릴 이유조차 없었다.
    fn undeliverable() -> Self;
}

/// The side that answers one kind of question: the screen in the app
/// ([`super::screen`]), a recorder in tests.
///
/// Every kind is delivered the same way, handing over the question and
/// returning the answer, so one trait names them all by their question and
/// answer. The screen acts on it at once, so `permission` is asked right before the
/// question reaches it, whether it reads or writes. Each family module names its own pairing (`GitStatusSink` and so on).
pub trait Deliver<Request, Reply>: Send + Sync {
    fn deliver(&self, request: Request, permission: &PhonePermission) -> Reply;
}

/// Ask `sink`, or answer `unavailable` when this hub has nobody to ask, such
/// as a listener started without a screen. Saying so keeps the phone from
/// reading a closed connection as an unexplained refusal.
pub fn deliver_or<Request, Reply>(
    sink: Option<&dyn Deliver<Request, Reply>>,
    request: Request,
    permission: &PhonePermission,
    unavailable: impl FnOnce(Request) -> Reply,
) -> Reply {
    match sink {
        Some(sink) => sink.deliver(request, permission),
        None => unavailable(request),
    }
}

/// 아직 화면의 답을 기다리는 왕복들.
pub struct PendingRoundTrips<T> {
    waiting: Mutex<HashMap<String, SyncSender<T>>>,
    next: AtomicU64,
}

impl<T> Default for PendingRoundTrips<T> {
    fn default() -> Self {
        Self {
            waiting: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
        }
    }
}

impl<T: RoundTrip> PendingRoundTrips<T> {
    /// One whole round trip: name it, hand it to the screen, wait for the answer
    /// for `within`, never longer than the kind's [`RoundTrip::DEADLINE`]. A
    /// hub in this process gives the whole deadline; one behind the screen
    /// link gives what is left of it (`screen_link`).
    ///
    /// `deliver` gets the trip's name and says whether a screen heard the
    /// question. When none did, the answer is [`RoundTrip::undeliverable`] at
    /// once and the seat is taken back: waiting out the deadline for a screen
    /// that never heard the question only makes the phone wait for nothing,
    /// and a phone pressing again while the window is closed would pile up
    /// seats nobody answers.
    pub fn ask(&self, within: Duration, deliver: impl FnOnce(&str) -> bool) -> T {
        const {
            assert!(
                T::DEADLINE.as_millis() <= ROUND_TRIP_DEADLINE.as_millis(),
                "a round trip may not outwait the phone's read timeout"
            );
        }
        let (request_id, slot) = self.open();
        if !deliver(&request_id) {
            self.cancel(&request_id);
            return T::undeliverable();
        }
        self.wait(&request_id, &slot, within.min(T::DEADLINE))
    }

    /// 왕복 하나를 연다. 돌려주는 것은 그 이름과, 결과가 도착할 자리다.
    ///
    /// 이름을 붙이는 곳은 기다리는 표를 가진 이쪽 하나다. 폰이 이름을 정하면 두
    /// 폰이 같은 이름을 보내는 날 한쪽의 답이 다른 쪽 질문에 붙는다.
    fn open(&self) -> (String, Receiver<T>) {
        let request_id = format!(
            "{}-{}",
            T::PREFIX,
            self.next.fetch_add(1, Ordering::Relaxed)
        );
        // 용량 1: 보내는 쪽이 받는 쪽을 기다리지 않는다. 마감을 넘겨 아무도 받지
        // 않게 된 자리에 화면이 뒤늦게 답해도, 그 답은 여기 담겼다가 조용히
        // 사라진다 — 화면 쪽 스레드가 그것 때문에 멈추지 않는다.
        let (sender, receiver) = sync_channel(1);
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.insert(request_id.clone(), sender);
        }
        (request_id, receiver)
    }

    /// 화면이 내놓은 결과. 모르는 이름은 버린다.
    ///
    /// 모르는 이름이 정상 경로다: 마감을 넘긴 왕복은 이미 자기 자리를 걷어 갔고,
    /// 그 뒤에 도착한 답은 아무도 기다리지 않는다. 그것을 오류로 만들면 화면은
    /// 자기 잘못이 아닌 실패를 보고하게 된다.
    pub fn settle(&self, request_id: &str, result: T) -> bool {
        let Ok(mut waiting) = self.waiting.lock() else {
            return false;
        };
        let Some(sender) = waiting.remove(request_id) else {
            return false;
        };
        sender.send(result).is_ok()
    }

    /// Takes back a seat nobody will answer: the screen never heard the
    /// question, or the deadline passed.
    fn cancel(&self, request_id: &str) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.remove(request_id);
        }
    }

    /// 결과를 `within` 동안 기다린다. 마감을 넘기면 그 왕복을 걷어 내고 실패로 답한다.
    fn wait(&self, request_id: &str, receiver: &Receiver<T>, within: Duration) -> T {
        receiver.recv_timeout(within).unwrap_or_else(|_| {
            self.cancel(request_id);
            T::timed_out()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Probe(&'static str);

    impl RoundTrip for Probe {
        const PREFIX: &'static str = "probe";
        const EVENT: &'static str = "hub://probe";

        fn undeliverable() -> Self {
            Self("전달 실패")
        }

        fn timed_out() -> Self {
            Self("시간 초과")
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct OtherKind(&'static str);

    impl RoundTrip for OtherKind {
        const PREFIX: &'static str = "git-status";
        const EVENT: &'static str = "hub://other";

        fn undeliverable() -> Self {
            Self("전달 실패")
        }

        fn timed_out() -> Self {
            Self("시간 초과")
        }
    }

    #[test]
    fn a_screen_answer_reaches_the_waiting_request() {
        let pending = PendingRoundTrips::<Probe>::default();
        let (request_id, receiver) = pending.open();

        assert!(pending.settle(&request_id, Probe("적용됨")));
        assert_eq!(
            pending.wait(&request_id, &receiver, Probe::DEADLINE),
            Probe("적용됨")
        );
    }

    /// The screen may answer while the question is still being handed over;
    /// the answer waits in its seat rather than being lost.
    #[test]
    fn asking_waits_for_the_screen_that_heard_the_question() {
        let pending = PendingRoundTrips::<Probe>::default();

        let answer = pending.ask(Probe::DEADLINE, |request_id| {
            pending.settle(request_id, Probe("적용됨"))
        });

        assert_eq!(answer, Probe("적용됨"));
    }

    /// No screen heard the question: the answer comes at once, not after the
    /// deadline, and no seat is left behind for an answer that will not come.
    #[test]
    fn a_question_no_screen_heard_is_answered_at_once() {
        let pending = PendingRoundTrips::<Probe>::default();
        let mut asked = None;
        let started = std::time::Instant::now();

        let answer = pending.ask(Probe::DEADLINE, |request_id| {
            asked = Some(request_id.to_string());
            false
        });

        assert_eq!(answer, Probe("전달 실패"));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        let asked = asked.expect("the question was offered to the screen");
        assert!(!pending.settle(&asked, Probe("늦은 답")));
    }

    /// 두 왕복이 서로의 답을 받아 가지 않는다. 받아 가면 승인 하나가 다른 질문에
    /// 붙고, 그 사실은 어느 화면에도 나타나지 않는다.
    #[test]
    fn two_requests_do_not_take_each_other_s_answer() {
        let pending = PendingRoundTrips::<Probe>::default();
        let (first, first_slot) = pending.open();
        let (second, second_slot) = pending.open();
        assert_ne!(first, second);

        pending.settle(&second, Probe("두 번째"));

        assert_eq!(
            pending.wait(&second, &second_slot, Probe::DEADLINE),
            Probe("두 번째")
        );
        assert!(first_slot.try_recv().is_err());
    }

    /// 마감을 넘긴 뒤 도착한 답은 아무도 기다리지 않는다. 그것을 실패로 보고하면
    /// 화면은 자기 잘못이 아닌 오류를 띄운다.
    #[test]
    fn an_answer_nobody_is_waiting_for_is_dropped_quietly() {
        let pending = PendingRoundTrips::<Probe>::default();

        assert!(!pending.settle("probe-없음", Probe("아무도")));
    }

    /// 두 종류가 한 이름 공간을 쓰지 않는다. 쓰면 한 폰의 답이 다른 폰의 질문에
    /// 붙고, 그 사실은 어느 화면에도 나타나지 않는다.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Quick(&'static str);

    impl RoundTrip for Quick {
        const PREFIX: &'static str = "quick";
        const EVENT: &'static str = "hub://quick";
        const DEADLINE: Duration = Duration::from_millis(10);

        fn undeliverable() -> Self {
            Self("전달 실패")
        }

        fn timed_out() -> Self {
            Self("시간 초과")
        }
    }

    /// A kind waits its own deadline, not the default, and then gives up on
    /// the screen: a later answer finds no seat.
    #[test]
    fn a_kind_waits_only_its_own_deadline() {
        let pending = PendingRoundTrips::<Quick>::default();
        let (request_id, receiver) = pending.open();
        let started = std::time::Instant::now();

        assert_eq!(
            pending.wait(&request_id, &receiver, Quick::DEADLINE),
            Quick("시간 초과")
        );
        assert!(
            started.elapsed() < ROUND_TRIP_DEADLINE / 4,
            "{:?}",
            started.elapsed()
        );
        assert!(!pending.settle(&request_id, Quick("늦은 답")));
    }

    /// A hub behind the screen link gives the time it has left, and the trip
    /// waits only that: past it, nobody passes the answer on.
    #[test]
    fn a_trip_waits_the_time_it_was_given() {
        let pending = PendingRoundTrips::<Probe>::default();
        let started = std::time::Instant::now();

        let answer = pending.ask(Duration::from_millis(10), |_| true);

        assert_eq!(answer, Probe("시간 초과"));
        assert!(
            started.elapsed() < ROUND_TRIP_DEADLINE / 4,
            "{:?}",
            started.elapsed()
        );
    }

    /// No hub may give more than the kind's own deadline.
    #[test]
    fn a_trip_never_waits_past_its_kind_s_deadline() {
        let pending = PendingRoundTrips::<Quick>::default();
        let started = std::time::Instant::now();

        let answer = pending.ask(ROUND_TRIP_DEADLINE, |_| true);

        assert_eq!(answer, Quick("시간 초과"));
        assert!(
            started.elapsed() < ROUND_TRIP_DEADLINE / 4,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn each_kind_names_its_own_round_trips() {
        let (probe_id, _probe_slot) = PendingRoundTrips::<Probe>::default().open();
        let (other_id, _other_slot) = PendingRoundTrips::<OtherKind>::default().open();

        assert!(probe_id.starts_with("probe-"), "{probe_id}");
        assert!(other_id.starts_with("git-status-"), "{other_id}");
    }
}
