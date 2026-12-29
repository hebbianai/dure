use super::open as admission;
use super::*;

/// Noon on 2026-12-14, UTC.
fn noon() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_249_600)
}

/// What notices that ask nothing may spend of the day, and of the pace.
const PLAIN: Reserve = Reserve::FOR_QUESTIONS;
const PLAIN_DAY: u32 = DAY_LIMIT - PLAIN.day;
const PLAIN_AT_ONCE: u32 = HUB_PACE.burst - PLAIN.pace;

fn put_day_count(home: &Path, count: u32) {
    let day = format!(r#"{{"version":1,"date":"2026-12-14","count":{count}}}"#);
    put_day_file(home, day.as_bytes());
}

fn put_day_file(home: &Path, bytes: &[u8]) {
    crate::private_record::write_bytes(&home.join(DAY_FILE), bytes).unwrap();
}

#[test]
fn utc_dates_and_the_wait_for_midnight() {
    assert_eq!(utc_date(noon()), "2026-12-14");
    assert_eq!(until_tomorrow(noon()), Duration::from_secs(12 * 60 * 60));
}

/// A restart refills the buckets, not the day: the count is a number and a
/// date on disk, written before a notice is admitted.
#[test]
fn the_days_count_survives_a_restart_and_holds_only_a_number_and_a_date() {
    let home = crate::fixture_files::private_root();
    let now = Instant::now();
    let mut first = admission(home.path(), noon());
    for _ in 0..3 {
        assert_eq!(first.admit("agent-a", now, noon(), PLAIN), Ok(()));
    }
    assert_eq!(
        day_file(home.path()),
        json!({ "version": 1, "date": "2026-12-14", "count": 3 })
    );
    let mut restarted = admission(home.path(), noon());
    assert_eq!(restarted.day.count, Some(3));

    put_day_count(home.path(), PLAIN_DAY - 1);
    let mut nearly_full = admission(home.path(), noon());
    assert_eq!(nearly_full.admit("agent-b", now, noon(), PLAIN), Ok(()));
    assert_eq!(
        nearly_full.admit("agent-c", now, noon(), PLAIN),
        Err(Refused::RateLimited(Duration::from_secs(12 * 60 * 60)))
    );
    // Another process of this home that counted meanwhile is heard too.
    assert_eq!(
        restarted.admit("agent-d", now, noon(), PLAIN),
        Err(Refused::RateLimited(Duration::from_secs(12 * 60 * 60)))
    );
    let tomorrow = noon() + Duration::from_secs(12 * 60 * 60);
    assert_eq!(nearly_full.admit("agent-c", now, tomorrow, PLAIN), Ok(()));
    assert_eq!(
        day_file(home.path()),
        json!({ "version": 1, "date": "2026-12-15", "count": 1 })
    );
}

/// A server's relays leave more of the day than this computer's own notices
/// do: they stop at 70 of its 100, whichever server sends them, and what this
/// computer sends itself still goes (#1297).
#[test]
fn relays_from_servers_leave_a_share_of_the_day_to_this_computers_own_notices() {
    let home = crate::fixture_files::private_root();
    let now = Instant::now();
    let relays = DAY_LIMIT - Reserve::FOR_THIS_COMPUTER.day;
    assert_eq!((relays, PLAIN_DAY), (70, 90));
    put_day_count(home.path(), relays - 1);
    let mut admission = admission(home.path(), noon());
    let mut relay = |server: &str| admission.admit(server, now, noon(), Reserve::FOR_THIS_COMPUTER);
    assert_eq!(relay("server:build box"), Ok(()));
    for server in ["server:build box", "server:other box"] {
        assert_eq!(
            relay(server),
            Err(Refused::RateLimited(Duration::from_secs(12 * 60 * 60))),
            "{server}"
        );
    }
    assert_eq!(admission.admit("command", now, noon(), PLAIN), Ok(()));
    assert_eq!(day_file(home.path())["count"], relays + 1);
}

// Two minutes between notices keeps even a single sender within its hourly budget.
fn send_agents(hub: &mut Admission, now: &mut Instant, wall: SystemTime, server: &str, n: u32) {
    for _ in 0..n {
        assert_eq!(
            hub.admit(server, *now, wall, Reserve::FOR_THIS_COMPUTER),
            Ok(())
        );
        *now += Duration::from_secs(120);
    }
}

#[test]
fn a_busy_servers_agents_leave_room_for_others_and_for_local_notices_and_questions() {
    let home = crate::fixture_files::private_root();
    let mut hub = admission(home.path(), noon());
    let mut now = Instant::now();
    let full = || Err(Refused::RateLimited(until_tomorrow(noon())));
    send_agents(&mut hub, &mut now, noon(), "server:busy", 35);
    assert_eq!(
        hub.admit("server:busy", now, noon(), Reserve::FOR_THIS_COMPUTER),
        full()
    );
    assert_eq!(day_file(home.path())["count"], 35);

    send_agents(&mut hub, &mut now, noon(), "server:second", 20);
    send_agents(&mut hub, &mut now, noon(), "server:third", 15);
    assert_eq!(
        hub.admit("server:second", now, noon(), Reserve::FOR_THIS_COMPUTER),
        full()
    );
    assert_eq!(day_file(home.path())["count"], 70);
    for _ in 70..90 {
        assert_eq!(hub.admit("command", now, noon(), PLAIN), Ok(()));
        now += Duration::from_secs(120);
    }
    assert_eq!(hub.admit("command", now, noon(), PLAIN), full());
    for _ in 90..100 {
        assert_eq!(
            hub.admit_computer(now, noon(), false, Reserve::NONE),
            Ok(())
        );
        now += HUB_PACE.refill;
    }
    assert_eq!(day_file(home.path())["count"], 100);
    assert_eq!(hub.day.by_server.len(), 3);
}

#[test]
fn a_server_starts_fresh_whenever_the_hubs_utc_date_changes() {
    let home = crate::fixture_files::private_root();
    let mut hub = admission(home.path(), noon());
    let mut now = Instant::now();
    for wall in [noon(), noon() + until_tomorrow(noon()), noon()] {
        send_agents(&mut hub, &mut now, wall, "server:box", 35);
        assert_eq!(
            hub.admit("server:box", now, wall, Reserve::FOR_THIS_COMPUTER),
            Err(Refused::RateLimited(until_tomorrow(wall)))
        );
        assert_eq!(
            day_file(home.path()),
            json!({"version": 1, "date": utc_date(wall), "count": 35})
        );
    }
    // A restart forgets the server's share but reads the same day's total.
    let mut restarted = admission(home.path(), noon());
    send_agents(&mut restarted, &mut now, noon(), "server:box", 35);
    assert_eq!(day_file(home.path())["count"], 70);
}

#[test]
fn refused_names_cannot_displace_a_server_or_spend_the_day() {
    let home = crate::fixture_files::private_root();
    let mut hub = admission(home.path(), noon());
    let mut now = Instant::now();
    let left = Reserve::FOR_THIS_COMPUTER;
    send_agents(&mut hub, &mut now, noon(), "server:busy", 35);
    for i in 0..5 {
        assert_eq!(hub.admit(&format!("server:{i}"), now, noon(), left), Ok(()));
    }
    for i in 5..505 {
        assert_eq!(
            hub.admit(&format!("server:{i}"), now, noon(), left),
            Err(Refused::RateLimited(HUB_PACE.refill))
        );
    }
    assert_eq!(hub.day.by_server.len(), 6);
    now += HUB_PACE.refill;
    assert_eq!(
        hub.admit("server:busy", now, noon(), left),
        Err(Refused::RateLimited(until_tomorrow(noon())))
    );
    assert_eq!(hub.admit("server:5", now, noon(), left), Ok(()));
    assert_eq!(day_file(home.path())["count"], 41);

    now += HUB_PACE.refill;
    let tomorrow = noon() + until_tomorrow(noon());
    for i in 0..70 {
        send_agents(&mut hub, &mut now, tomorrow, &format!("server:{i}"), 1);
    }
    for server in ["server:new", "server:0"] {
        assert_eq!(
            hub.admit(server, now, tomorrow, left),
            Err(Refused::RateLimited(until_tomorrow(tomorrow)))
        );
    }
    assert_eq!(hub.day.by_server.len(), 70);
}

#[test]
fn a_server_at_its_limit_spends_neither_its_burst_nor_the_hubs() {
    let home = crate::fixture_files::private_root();
    let mut hub = admission(home.path(), noon());
    let mut now = Instant::now();
    let left = Reserve::FOR_THIS_COMPUTER;
    send_agents(&mut hub, &mut now, noon(), "server:busy", 35);
    // Let the rolling hour expire before checking the sender's full burst.
    now += Duration::from_secs(60 * 60);
    let midnight = noon() + until_tomorrow(noon());
    let before = midnight - Duration::from_secs(1);
    assert_eq!(
        hub.admit("server:busy", now, before, left),
        Err(Refused::RateLimited(Duration::from_secs(1)))
    );
    // Midnight refills the day alone. The same sender still has three
    // notices at once and the hub has five.
    now += Duration::from_secs(1);
    for server in [
        "server:busy",
        "server:busy",
        "server:busy",
        "server:b",
        "server:b",
    ] {
        assert_eq!(hub.admit(server, now, midnight, left), Ok(()));
    }
    assert_eq!(day_file(home.path())["count"], 5);
}

#[test]
fn a_failed_day_write_spends_none_of_a_servers_share() {
    let home = crate::fixture_files::private_root();
    let missing = home.path().join("missing");
    let mut hub = admission(&missing, noon());
    let mut now = Instant::now();
    let left = Reserve::FOR_THIS_COMPUTER;
    assert_eq!(
        hub.admit("server:box", now, noon(), left),
        Err(Refused::Unavailable)
    );
    assert!(hub.day.by_server.is_empty());
    std::fs::create_dir(&missing).unwrap();
    send_agents(&mut hub, &mut now, noon(), "server:box", 35);
    assert_eq!(
        hub.admit("server:box", now, noon(), left),
        Err(Refused::RateLimited(until_tomorrow(noon())))
    );
    assert_eq!(day_file(&missing)["count"], 35);
}

/// A count that cannot be read is a full day, and the next UTC day writes a
/// new one by itself.
#[test]
fn an_unreadable_count_is_a_full_day_and_the_next_day_starts_anew() {
    for unreadable in [
        &b"not json"[..],
        br#"{"version":2,"date":"2026-12-14","count":0}"#,
        br#"{"version":1,"date":"2026-12-14","count":0,"text":"x"}"#,
    ] {
        let home = crate::fixture_files::private_root();
        put_day_file(home.path(), unreadable);
        let now = Instant::now();
        let mut admission = admission(home.path(), noon());
        assert!(matches!(
            admission.admit_computer(now, noon(), false, PLAIN),
            Err(ComputerLimit::Day(_, _, None))
        ));
        assert_eq!(
            admission.admit("agent-a", now, noon(), PLAIN),
            Err(Refused::RateLimited(Duration::from_secs(12 * 60 * 60))),
            "{}",
            String::from_utf8_lossy(unreadable)
        );
        let tomorrow = noon() + Duration::from_secs(12 * 60 * 60 + 1);
        assert_eq!(admission.admit("agent-a", now, tomorrow, PLAIN), Ok(()));
        assert_eq!(
            day_file(home.path()),
            json!({ "version": 1, "date": "2026-12-15", "count": 1 })
        );
    }
}

/// The hub's pace bounds every sender together, and a notice it refuses is
/// charged to no budget: a sender refused now still has all of its own.
#[test]
fn twenty_senders_cannot_pass_the_hub_and_a_refusal_charges_nothing() {
    let home = crate::fixture_files::private_root();
    let start = Instant::now();
    let mut admission = admission(home.path(), noon());
    let admitted = (0..20)
        .filter(|sender| {
            admission
                .admit(&format!("agent-{sender}"), start, noon(), PLAIN)
                .is_ok()
        })
        .count();
    assert_eq!(admitted, 5);
    assert_eq!(day_file(home.path())["count"], 5);
    // The senders the hub refused were charged nothing: they have no budget.
    let table = format!("{:?}", admission.senders);
    assert!(table.contains("\"agent-4\""), "{table}");
    assert!(!table.contains("\"agent-5\""), "{table}");

    // A notice its sender's budget refuses charges the hub nothing either:
    // the hub's other two go to two other senders.
    let mut fresh = self::admission(home.path(), noon());
    for _ in 0..3 {
        assert_eq!(fresh.admit("agent-a", start, noon(), PLAIN), Ok(()));
    }
    assert!(matches!(
        fresh.admit("agent-a", start, noon(), PLAIN),
        Err(Refused::RateLimited(_))
    ));
    for sender in ["agent-b", "agent-c"] {
        assert_eq!(
            fresh.admit(sender, start, noon(), PLAIN),
            Ok(()),
            "{sender}"
        );
    }
    assert!(matches!(
        fresh.admit("agent-d", start, noon(), PLAIN),
        Err(Refused::RateLimited(_))
    ));
}

/// A share of this computer's pace and day is kept for questions (#3229):
/// a notice that asks nothing leaves it, kept or not, and a question may
/// spend it. All of them together stay within the same pace and day.
#[test]
fn a_share_of_this_computers_limits_is_kept_for_questions() {
    let home = crate::fixture_files::private_root();
    let start = Instant::now();
    let question = Reserve::NONE;
    let mut admission = admission(home.path(), noon());
    for _ in 0..PLAIN_AT_ONCE {
        assert_eq!(
            admission.admit_computer(start, noon(), false, PLAIN),
            Ok(())
        );
    }
    assert_eq!(
        admission.admit_computer(start, noon(), false, PLAIN),
        Err(ComputerLimit::Pace(HUB_PACE.refill, PLAIN))
    );
    assert_eq!(
        admission.admit("command", start, noon(), PLAIN),
        Err(Refused::RateLimited(HUB_PACE.refill))
    );
    assert_eq!(
        admission.admit_computer(start, noon(), false, question),
        Ok(())
    );
    // The whole pace is spent now, for a question too.
    let spent = admission.admit_computer(start, noon(), false, question);
    assert_eq!(spent, Err(ComputerLimit::Pace(HUB_PACE.refill, question)));
    assert_eq!(
        spent.unwrap_err().json(),
        json!({ "limit": "pace", "most": 6, "againInMs": 60_000 })
    );
    // What comes back first is the question's again.
    assert_eq!(
        admission.admit_computer(start, noon(), false, PLAIN),
        Err(ComputerLimit::Pace(HUB_PACE.refill * 2, PLAIN))
    );
    let minute = start + HUB_PACE.refill;
    assert_eq!(
        admission.admit_computer(minute, noon(), false, PLAIN),
        Err(ComputerLimit::Pace(HUB_PACE.refill, PLAIN))
    );
    assert_eq!(
        admission.admit_computer(minute, noon(), false, question),
        Ok(())
    );

    // A muted agent's question alerts nobody: it leaves the questions' share
    // as a notice that asks nothing does, and the next question has it.
    let mut quiet = self::admission(home.path(), noon());
    for _ in 0..PLAIN_AT_ONCE {
        assert_eq!(quiet.admit_computer(start, noon(), true, question), Ok(()));
    }
    assert_eq!(
        quiet.admit_computer(start, noon(), true, question),
        Err(ComputerLimit::Pace(HUB_PACE.refill, PLAIN))
    );
    assert_eq!(quiet.admit_computer(start, noon(), false, question), Ok(()));

    put_day_count(home.path(), PLAIN_DAY);
    let mut day = self::admission(home.path(), noon());
    let half_day = Duration::from_secs(12 * 60 * 60);
    assert!(matches!(
        day.admit_computer(start, noon(), false, PLAIN),
        Err(ComputerLimit::Day(wait, PLAIN, Some(_))) if wait == half_day
    ));
    assert_eq!(
        day.admit("command", start, noon(), PLAIN),
        Err(Refused::RateLimited(half_day))
    );
    // One a minute, past the six at once.
    for asked in 0..PLAIN.day {
        let at = start + HUB_PACE.refill * asked;
        assert_eq!(
            day.admit_computer(at, noon(), false, question),
            Ok(()),
            "{asked}"
        );
    }
    assert_eq!(day_file(home.path())["count"], DAY_LIMIT);
    let later = start + HUB_PACE.refill * PLAIN.day;
    let full = day.admit_computer(later, noon(), false, question);
    assert!(matches!(full, Err(ComputerLimit::Day(_, Reserve::NONE, _))));
    assert_eq!(
        full.unwrap_err().json(),
        json!({ "limit": "day", "most": 100, "againInMs": 43_200_000 })
    );
}

/// A kept notice names the limit on individual alerts and how long it
/// holds (#3151). A full day bundles messages even after a burst.
#[test]
fn this_computers_limit_is_named_with_how_long_it_holds() {
    let home = crate::fixture_files::private_root();
    let start = Instant::now();
    let mut admission = admission(home.path(), noon());
    for _ in 0..PLAIN_AT_ONCE {
        assert_eq!(
            admission.admit_computer(start, noon(), false, PLAIN),
            Ok(())
        );
    }
    let paced = admission.admit_computer(start, noon(), false, PLAIN);
    assert_eq!(paced, Err(ComputerLimit::Pace(HUB_PACE.refill, PLAIN)));
    assert_eq!(
        paced.unwrap_err().json(),
        json!({ "limit": "pace", "most": 5, "againInMs": 60_000, "forQuestions": 1 })
    );

    put_day_count(home.path(), DAY_LIMIT);
    let mut full = self::admission(home.path(), noon());
    let day = full.admit_computer(start, noon(), false, PLAIN);
    let first = Summary {
        count: 1,
        at: noon(),
        pending_until: None,
    };
    assert_eq!(
        day,
        Err(ComputerLimit::Day(
            Duration::from_secs(12 * 60 * 60),
            PLAIN,
            Some(first)
        ))
    );
    assert_eq!(
        day.unwrap_err().json(),
        json!({ "limit": "day", "most": 90, "againInMs": 43_200_000, "forQuestions": 10 })
    );
    // Its pace, spent as well, holds for less than the day.
    assert_eq!(
        admission.admit_computer(start, noon(), false, PLAIN),
        Err(ComputerLimit::Day(
            Duration::from_secs(12 * 60 * 60),
            PLAIN,
            Some(first)
        ))
    );
    assert_eq!(ComputerLimit::Unavailable.json(), Value::Null);
}

fn summary(admission: &mut Admission, now: Instant, wall: SystemTime) -> Summary {
    let Err(ComputerLimit::Day(_, _, Some(summary))) =
        admission.admit_computer(now, wall, false, PLAIN)
    else {
        panic!("expected a summary past the daily limit");
    };
    summary
}

#[test]
fn one_summary_per_ten_minutes_and_a_fresh_utc_day_with_the_same_v1_file() {
    let home = crate::fixture_files::private_root();
    let start = Instant::now();
    put_day_count(home.path(), PLAIN_DAY - 1);
    let mut hub = admission(home.path(), noon());
    assert_eq!(hub.admit_computer(start, noon(), false, PLAIN), Ok(()));
    assert!(matches!(
        hub.admit_computer(start, noon(), true, PLAIN),
        Err(ComputerLimit::Day(_, _, None))
    ));
    let first = summary(&mut hub, start, noon());
    assert_eq!(first.text(), "1 new message in Work");
    assert_eq!(first.pending_until, None);

    let ten = Duration::from_secs(600);
    let before = ten - Duration::from_millis(1);
    assert!(matches!(
        hub.admit_computer(start, noon(), true, PLAIN),
        Err(ComputerLimit::Day(_, _, None))
    ));
    let second = summary(&mut hub, start + before, noon() + before);
    assert_eq!(second.pending_until, Some(start + ten));
    assert_eq!(second.at, noon() + ten);
    assert_eq!(second.count, 1);
    let next = summary(&mut hub, start + ten, noon() + ten);
    assert_eq!(next.pending_until, None);
    assert_eq!(next.text(), "2 new messages in Work");
    assert_eq!(hub.day.flush(start + ten, start + ten, noon() + ten), None);
    // A new backend sees the same v1 day, spent but for the questions'
    // share, with no pending count.
    let full = json!({ "version": 1, "date": "2026-12-14", "count": PLAIN_DAY });
    assert_eq!(day_file(home.path()), full);
    let mut restarted = admission(home.path(), noon());
    assert_eq!(summary(&mut restarted, start, noon()), first);
    assert!(matches!(
        hub.admit("command", start + ten, noon() + ten, PLAIN),
        Err(Refused::RateLimited(_))
    ));

    let tomorrow = noon() + until_tomorrow(noon());
    assert_eq!(
        hub.admit_computer(start + ten, tomorrow, false, PLAIN),
        Ok(())
    );
    assert!(hub.day.summary.is_none());
    assert_eq!(
        day_file(home.path()),
        json!({ "version": 1, "date": "2026-12-15", "count": 1 })
    );
}

#[test]
fn the_timer_flushes_the_last_messages_once_and_starts_the_next_window() {
    let home = crate::fixture_files::private_root();
    let start = Instant::now();
    put_day_count(home.path(), DAY_LIMIT);
    let mut hub = admission(home.path(), noon());
    summary(&mut hub, start, noon());
    let due = start + SUMMARY_INTERVAL;
    for count in 1..=2 {
        let held = summary(&mut hub, start, noon());
        assert_eq!(held.pending_until, Some(due));
        assert_eq!(held.count, count);
    }
    assert_eq!(hub.day.flush(due, start, noon()), None);
    let wall = noon() + SUMMARY_INTERVAL;
    assert_eq!(hub.day.flush(due, due, wall).unwrap().count, 2);
    assert_eq!(hub.day.flush(due, due, wall), None);
    let next = summary(&mut hub, due, wall);
    assert_eq!(next.pending_until, Some(due + SUMMARY_INTERVAL));
    assert_eq!(next.count, 1);
}

#[test]
fn a_count_that_cannot_be_written_admits_nothing() {
    let home = crate::fixture_files::private_root();
    let mut admission = Admission {
        senders: SenderBudgets::default(),
        hub: SenderBudgets::new(HUB_PACE),
        day: Day::open(home.path().join("missing").join(DAY_FILE), noon()),
    };
    let now = Instant::now();
    assert_eq!(
        admission.admit("agent-a", now, noon(), PLAIN),
        Err(Refused::Unavailable)
    );
    // Nothing was charged: once the count can be kept, the sender still has
    // its three and the hub its five for notices that ask nothing.
    std::fs::create_dir(home.path().join("missing")).unwrap();
    for _ in 0..3 {
        assert_eq!(admission.admit("agent-a", now, noon(), PLAIN), Ok(()));
    }
    for sender in ["agent-b", "agent-c"] {
        assert_eq!(
            admission.admit(sender, now, noon(), PLAIN),
            Ok(()),
            "{sender}"
        );
    }
    assert!(matches!(
        admission.admit("agent-d", now, noon(), PLAIN),
        Err(Refused::RateLimited(_))
    ));
}
