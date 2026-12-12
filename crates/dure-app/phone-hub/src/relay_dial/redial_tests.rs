use super::*;

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn replaced_after(lasted: Duration) -> RoundEnd {
    RoundEnd::Registered {
        lasted,
        by_relay: true,
    }
}

fn broken_after(lasted: Duration) -> RoundEnd {
    RoundEnd::Registered {
        lasted,
        by_relay: false,
    }
}

fn waits(redial: &mut Redial, end: RoundEnd, rounds: usize) -> Vec<u64> {
    (0..rounds)
        .map(|_| redial.wait_after(end).as_secs())
        .collect()
}

#[test]
fn rounds_that_never_register_double_up_to_the_ceiling() {
    let mut redial = Redial::new(REDIAL);
    assert_eq!(
        waits(&mut redial, RoundEnd::Unregistered, 8),
        [1, 2, 4, 8, 16, 32, 60, 60]
    );
}

/// The wait after a round is decided by that round. A registration that
/// lasted hours after the relay came back is followed by the first wait, not
/// by the one the outage before it had grown to.
#[test]
fn a_registration_that_lasted_starts_the_waits_over_at_once() {
    let mut redial = Redial::new(REDIAL);
    waits(&mut redial, RoundEnd::Unregistered, 10);

    assert_eq!(
        redial.wait_after(broken_after(seconds(3 * 3600))),
        seconds(1)
    );
    assert_eq!(
        waits(&mut redial, RoundEnd::Unregistered, 3),
        [2, 4, 8],
        "and a failure after it backs off from the start"
    );
    assert_eq!(
        redial.wait_after(replaced_after(REDIAL.lasting)),
        seconds(1)
    );
}

/// A registration the relay ends before it lasted is taken for a replacement
/// by another computer with this identity, and the waits grow past the
/// ordinary ceiling.
#[test]
fn registrations_the_relay_ends_early_back_off_for_minutes() {
    let mut redial = Redial::new(REDIAL);
    assert_eq!(
        waits(&mut redial, replaced_after(seconds(1)), 11),
        [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]
    );
    assert_eq!(
        redial.wait_after(replaced_after(REDIAL.lasting)),
        seconds(1),
        "one that lasted starts them over"
    );
}

/// A registration the network broke early is no replacement: it backs off as
/// a failed round does. Without this, a flaky network would leave phones
/// without the computer for minutes.
#[test]
fn registrations_broken_early_keep_the_ordinary_ceiling() {
    let mut redial = Redial::new(REDIAL);
    assert_eq!(
        waits(&mut redial, broken_after(seconds(5)), 8),
        [1, 2, 4, 8, 16, 32, 60, 60]
    );

    let mut redial = Redial::new(REDIAL);
    waits(&mut redial, replaced_after(seconds(1)), 10);
    assert_eq!(
        redial.wait_after(RoundEnd::Unregistered),
        seconds(60),
        "a relay that is not there is asked within the ordinary ceiling"
    );
}

/// One identity, two computers, the relay as #1412 left it: the last
/// registration of a server id is its route, and the one it replaces is
/// ended. Played in virtual time with the waits a hub uses.
struct TwoCopies {
    hubs: [Computer; 2],
    /// The hub whose registration is the route.
    holder: Option<usize>,
    now: Duration,
    registrations: Vec<Duration>,
    held: [Duration; 2],
}

struct Computer {
    redial: Redial,
    /// When it registers next. `None` while it holds the route.
    wakes: Option<Duration>,
    registered: Duration,
}

impl TwoCopies {
    /// Both computers start together, the second a moment after the first.
    fn start() -> Self {
        let computer = |wakes| Computer {
            redial: Redial::new(REDIAL),
            wakes: Some(wakes),
            registered: Duration::ZERO,
        };
        Self {
            hubs: [
                computer(Duration::ZERO),
                computer(Duration::from_millis(50)),
            ],
            holder: None,
            now: Duration::ZERO,
            registrations: Vec::new(),
            held: [Duration::ZERO; 2],
        }
    }

    fn run_until(&mut self, end: Duration) {
        loop {
            let (hub, wakes) = self
                .hubs
                .iter()
                .enumerate()
                .filter_map(|(hub, copy)| copy.wakes.map(|wakes| (hub, wakes)))
                .min_by_key(|(_, wakes)| *wakes)
                .expect("one copy is always waiting");
            if wakes > end {
                self.hold_until(end);
                return;
            }
            self.hold_until(wakes);
            self.register(hub);
        }
    }

    fn hold_until(&mut self, at: Duration) {
        if let Some(holder) = self.holder {
            self.held[holder] += at - self.now;
        }
        self.now = at;
    }

    fn register(&mut self, hub: usize) {
        self.registrations.push(self.now);
        if let Some(replaced) = self.holder.replace(hub) {
            let copy = &mut self.hubs[replaced];
            let wait = copy
                .redial
                .wait_after(replaced_after(self.now - copy.registered));
            copy.wakes = Some(self.now + wait);
        }
        let copy = &mut self.hubs[hub];
        copy.wakes = None;
        copy.registered = self.now;
    }

    fn registrations_between(&self, from: Duration, to: Duration) -> usize {
        self.registrations
            .iter()
            .filter(|at| (from..to).contains(*at))
            .count()
    }
}

/// Before the hub backed off after a replacement, two copies registered about
/// once a second each, all day. Now they settle within minutes: a few
/// registrations every five minutes, and one copy holds the route nearly all
/// of the time.
#[test]
fn two_copies_of_one_identity_settle_with_one_holding_the_route() {
    let minute = seconds(60);
    let mut copies = TwoCopies::start();

    copies.run_until(15 * minute);
    let settling = copies.registrations.len();
    assert!(settling <= 30, "{settling} registrations while settling");

    let held_before = copies.held;
    copies.run_until(75 * minute);
    let hour = copies.registrations_between(15 * minute, 75 * minute);
    assert!(
        hour <= 26,
        "{hour} registrations in an hour: more than two every five minutes"
    );
    let held = [0, 1].map(|hub| copies.held[hub] - held_before[hub]);
    let most = held.iter().max().copied().unwrap_or_default();
    assert!(
        most >= 60 * minute * 99 / 100,
        "neither copy held the route: {held:?}"
    );
}
