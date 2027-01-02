use super::*;
use std::sync::Arc;
use std::thread;

const STEADY: Inspection = Inspection {
    changed: false,
    cpu_percent: Some(0),
};

/// A pace whose last input was long ago.
fn pace() -> (InspectionPace, Instant) {
    (InspectionPace::default(), Instant::now())
}

#[test]
fn a_steady_host_waits_one_step_longer_each_time_up_to_the_last() {
    let (pace, now) = pace();
    let waits: Vec<_> = (0..6).map(|_| pace.after(STEADY, now)).collect();
    assert_eq!(
        waits,
        [
            INTERVALS[1],
            INTERVALS[2],
            INTERVALS[3],
            INTERVALS[3],
            INTERVALS[3],
            INTERVALS[3]
        ]
    );
    assert_eq!(pace.current_interval(), INTERVALS[3]);
}

#[test]
fn a_change_a_busy_program_or_an_unread_load_keeps_the_first_step() {
    let (pace, now) = pace();
    for inspection in [
        Inspection {
            changed: true,
            ..STEADY
        },
        Inspection {
            cpu_percent: Some(ProcessLoadObservation::IDLE_CPU_PERCENT),
            ..STEADY
        },
        Inspection {
            cpu_percent: None,
            ..STEADY
        },
    ] {
        pace.after(STEADY, now);
        pace.after(STEADY, now);
        assert_eq!(pace.after(inspection, now), INTERVALS[0], "{inspection:?}");
    }
}

#[test]
fn input_in_the_focus_window_keeps_the_first_step() {
    let (pace, typed) = pace();
    pace.saw_input(typed);
    assert_eq!(pace.after(STEADY, typed + FOCUS_WINDOW / 2), INTERVALS[0]);
    assert_eq!(
        pace.after(STEADY, typed + FOCUS_WINDOW - Duration::from_millis(1)),
        INTERVALS[0]
    );
    assert_eq!(pace.after(STEADY, typed + FOCUS_WINDOW), INTERVALS[1]);
}

/// A program that writes, however often and however little CPU it uses, is
/// inspected at the first step: never more often than that.
#[test]
fn output_keeps_the_first_step_and_never_brings_an_inspection_sooner() {
    let (pace, now) = pace();
    assert_eq!(pace.after(STEADY, now), INTERVALS[1]);
    // Output at the first step and while slowed alike.
    pace.saw_output();
    let inspected = Instant::now();
    assert_eq!(pace.after(STEADY, inspected), INTERVALS[0]);
    for _ in 0..1_000 {
        pace.saw_output();
    }
    assert!(!pace.is_due(inspected + INTERVALS[0] - Duration::from_millis(1)));
    assert!(pace.is_due(inspected + INTERVALS[0]));
    assert_eq!(pace.after(STEADY, inspected + INTERVALS[0]), INTERVALS[0]);
    // Once it stops writing, the steps go on.
    assert_eq!(pace.after(STEADY, inspected + INTERVALS[0]), INTERVALS[1]);
}

/// A program writing about once a second: output just after the step went
/// up wakes the wait, but the inspection stays one first step after the last.
#[test]
fn output_right_after_a_step_up_waits_for_the_first_step() {
    let (pace, inspected) = pace();
    assert_eq!(pace.after(STEADY, inspected), INTERVALS[1]);
    pace.saw_output();
    assert!(!pace.is_due(inspected + INTERVALS[0] - Duration::from_millis(1)));
    assert!(pace.is_due(inspected + INTERVALS[0]));
    assert_eq!(
        pace.next_wait(inspected + Duration::from_millis(10)),
        INTERVALS[0] - Duration::from_millis(10)
    );
}

#[test]
fn the_waits_an_observation_lasts_through_keep_one_to_spare() {
    let (pace, now) = pace();
    assert_eq!(pace.waits_through_next(), INTERVALS[0] + INTERVALS[1]);
    for step in 1..INTERVALS.len() {
        pace.after(STEADY, now);
        let next = INTERVALS[(step + 1).min(INTERVALS.len() - 1)];
        assert_eq!(pace.waits_through_next(), INTERVALS[step] + next);
    }
}

#[test]
fn output_input_or_a_change_makes_a_slowed_inspection_due_and_wakes_its_wait() {
    for wake in [
        (|pace: &InspectionPace| pace.saw_output()) as fn(&InspectionPace),
        |pace| pace.saw_input(Instant::now()),
        |pace| pace.saw_change(),
    ] {
        let pace = Arc::new(InspectionPace::default());
        let long_ago = Instant::now() - FOCUS_WINDOW * 2;
        pace.after(STEADY, long_ago);
        // The last inspection a first step ago: the wake makes it due now.
        let now = Instant::now() - INTERVALS[0];
        pace.after(STEADY, now);
        assert!(!pace.is_due(Instant::now()));
        let waiting = {
            let pace = Arc::clone(&pace);
            thread::spawn(move || {
                let started = Instant::now();
                assert!(pace.wait(INTERVALS[3]));
                started.elapsed()
            })
        };
        thread::sleep(Duration::from_millis(50));
        wake(&pace);
        let waited = waiting.join().unwrap();
        assert!(waited < INTERVALS[1], "{waited:?}");
        assert!(pace.is_due(Instant::now()));
        assert_eq!(pace.next_wait(Instant::now()), Duration::ZERO);
    }
}

#[test]
fn a_wait_at_the_first_step_is_not_cut_short() {
    let pace = InspectionPace::default();
    pace.saw_output();
    pace.saw_input(Instant::now());
    pace.saw_change();
    let started = Instant::now();
    assert!(pace.wait(Duration::from_millis(100)));
    assert!(started.elapsed() >= Duration::from_millis(100));
}

#[test]
fn the_host_ticks_while_the_inspection_waits_longer() {
    let (pace, now) = pace();
    // The first inspection one step after the start, as before.
    assert!(!pace.is_due(now));
    assert!(pace.next_wait(now) <= TICK);
    for _ in 0..3 {
        pace.after(STEADY, now);
    }
    // At 4 s between inspections the wait is still one tick; the inspection
    // is due on time.
    assert_eq!(pace.next_wait(now), TICK);
    assert_eq!(
        pace.next_wait(now + INTERVALS[3] - Duration::from_millis(200)),
        Duration::from_millis(200)
    );
    assert!(!pace.is_due(now + INTERVALS[3] - Duration::from_millis(1)));
    assert!(pace.is_due(now + INTERVALS[3]));
}

#[test]
fn stopping_ends_a_wait_at_once() {
    let pace = Arc::new(InspectionPace::default());
    let waiting = {
        let pace = Arc::clone(&pace);
        thread::spawn(move || {
            let started = Instant::now();
            (pace.wait(INTERVALS[3]), started.elapsed())
        })
    };
    thread::sleep(Duration::from_millis(50));
    pace.stop();
    let (going_on, waited) = waiting.join().unwrap();
    assert!(!going_on);
    assert!(waited < INTERVALS[1], "{waited:?}");
    assert!(!pace.wait(INTERVALS[3]));
}
