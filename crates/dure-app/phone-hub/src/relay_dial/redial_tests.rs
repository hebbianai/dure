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

/// The longest wait after `end`.
fn longest(redial: &mut Redial, end: RoundEnd) -> Duration {
    *redial.range_after(end).end()
}

/// The longest wait after each of `rounds` rounds, in seconds.
fn waits(redial: &mut Redial, end: RoundEnd, rounds: usize) -> Vec<u64> {
    (0..rounds)
        .map(|_| longest(redial, end).as_secs())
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
        longest(&mut redial, broken_after(seconds(3 * 3600))),
        seconds(1)
    );
    assert_eq!(
        waits(&mut redial, RoundEnd::Unregistered, 3),
        [2, 4, 8],
        "and a failure after it backs off from the start"
    );
    assert_eq!(
        longest(&mut redial, replaced_after(REDIAL.lasting)),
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
        longest(&mut redial, replaced_after(REDIAL.lasting)),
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
        longest(&mut redial, RoundEnd::Unregistered),
        seconds(60),
        "a relay that is not there is asked within the ordinary ceiling"
    );
}

/// A single drop is still retried within the first wait, a second. When in that
/// second is chance, because the hub can't tell it from a relay that let go of
/// everyone.
#[test]
fn the_first_wait_after_a_drop_is_any_moment_of_the_first_second() {
    let waits: Vec<_> = (0..400)
        .map(|_| Redial::new(REDIAL).wait_after(broken_after(seconds(3600))))
        .collect();
    let [soonest, latest] = [waits.iter().min(), waits.iter().max()].map(Option::unwrap);
    assert!(*latest <= REDIAL.first, "{latest:?}");
    assert!(
        *soonest < REDIAL.first / 4 && *latest > REDIAL.first * 3 / 4,
        "every wait is between {soonest:?} and {latest:?}"
    );
}

/// Only a wait that a copied identity may be behind has a least: half of the
/// longest. The other copy has to hold the route for that long.
#[test]
fn only_a_replaced_registration_waits_at_least_half() {
    let mut redial = Redial::new(REDIAL);
    for longest in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300].map(seconds) {
        assert_eq!(
            redial.range_after(replaced_after(seconds(1))),
            longest / 2..=longest
        );
    }
    for end in [
        RoundEnd::Unregistered,
        broken_after(seconds(1)),
        replaced_after(REDIAL.lasting),
    ] {
        assert_eq!(*redial.range_after(end).start(), Duration::ZERO, "{end:?}");
    }
}

/// How long after the relay is back each of the computers it had registers
/// again, when each waits as `wait` says. The relay lets go of all of them at
/// the same instant and is gone for `outage`. Every dial is answered or refused
/// at once, so nothing but the waits keeps them apart.
fn returns(outage: Duration, wait: impl Fn(&mut Redial, RoundEnd) -> Duration) -> Vec<Duration> {
    let mut returns: Vec<_> = (0..dure_relay::MAX_LIVE_SERVERS)
        .map(|_| {
            let mut redial = Redial::new(REDIAL);
            let mut dials = wait(&mut redial, replaced_after(seconds(3600)));
            while dials < outage {
                dials += wait(&mut redial, RoundEnd::Unregistered);
            }
            dials - outage
        })
        .collect();
    returns.sort();
    returns
}

/// The most of `returns`, in order, that fall within one `window`.
fn most_within(window: Duration, returns: &[Duration]) -> usize {
    returns
        .iter()
        .enumerate()
        .map(|(first, from)| returns[first..].partition_point(|at| *at < *from + window))
        .max()
        .unwrap_or_default()
}

/// The relay has as many computers as it takes, restarts, and they come back
/// apart. `--nocapture` prints how, beside the same waits without chance.
#[test]
fn a_relay_restart_does_not_bring_every_computer_back_at_once() {
    const RESTARTS: usize = 200;
    let everyone = dure_relay::MAX_LIVE_SERVERS;
    println!("{everyone} computers, {RESTARTS} restarts of each length");
    println!("gone | fixed waits: all back at once after");
    println!(
        "     | at random: most in 100 ms (median, worst), in 1 s | half, 95%, all back after"
    );
    for outage in [0, 2, 5, 10, 30, 60, 120, 600].map(seconds) {
        let fixed = returns(outage, longest);
        assert_eq!(most_within(Duration::from_millis(1), &fixed), everyone);

        let restarts: Vec<_> = (0..RESTARTS)
            .map(|_| returns(outage, Redial::wait_after))
            .collect();
        let over_restarts = |of: &dyn Fn(&[Duration]) -> usize| {
            let mut each: Vec<_> = restarts.iter().map(|returns| of(returns)).collect();
            each.sort_unstable();
            (each[RESTARTS / 2], each[RESTARTS - 1])
        };
        let (at_once, worst) =
            over_restarts(&|returns| most_within(Duration::from_millis(100), returns));
        let (in_a_second, _) = over_restarts(&|returns| most_within(seconds(1), returns));
        let mut last: Vec<_> = restarts
            .iter()
            .map(|returns| returns[everyone - 1])
            .collect();
        last.sort();
        let mut all = restarts.concat();
        all.sort();
        let [half, most] = [all.len() / 2, all.len() * 95 / 100].map(|at| all[at]);
        println!(
            "{outage:?} | {:?} | {at_once}, {worst}, {in_a_second} | {half:.1?}, {most:.1?}, {:.1?}",
            fixed[0],
            last[RESTARTS / 2],
        );

        assert!(
            worst <= everyone / 4,
            "{worst} computers came back within 100 ms after {outage:?}"
        );
        assert!(last[RESTARTS - 1] <= REDIAL.ceiling, "{last:?}");
    }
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
/// of the time. Their waits are chance, so many pairs have to.
#[test]
fn two_copies_of_one_identity_settle_with_one_holding_the_route() {
    let minute = seconds(60);
    for _ in 0..500 {
        let mut copies = TwoCopies::start();

        copies.run_until(15 * minute);
        let settling = copies.registrations.len();
        assert!(settling <= 40, "{settling} registrations while settling");

        let held_before = copies.held;
        copies.run_until(75 * minute);
        let hour = copies.registrations_between(15 * minute, 75 * minute);
        assert!(
            hour <= 50,
            "{hour} registrations in an hour: more than two every 2.5 minutes"
        );
        let held = [0, 1].map(|hub| copies.held[hub] - held_before[hub]);
        let most = held.iter().max().copied().unwrap_or_default();
        assert!(
            most >= 60 * minute * 99 / 100,
            "neither copy held the route: {held:?}"
        );
    }
}
