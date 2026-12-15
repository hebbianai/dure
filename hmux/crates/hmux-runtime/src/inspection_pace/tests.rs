use super::*;
use std::sync::Arc;
use std::thread;

const STEADY: Inspection = Inspection {
    changed: false,
    cpu_percent: Some(0),
};

#[test]
fn a_steady_host_waits_one_step_longer_each_time_up_to_the_last() {
    let pace = InspectionPace::default();
    let now = Instant::now();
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
}

#[test]
fn a_change_a_busy_program_or_an_unread_load_keeps_the_first_step() {
    let pace = InspectionPace::default();
    let now = Instant::now();
    pace.after(STEADY, now);
    pace.after(STEADY, now);
    let changed = Inspection {
        changed: true,
        ..STEADY
    };
    assert_eq!(pace.after(changed, now), INTERVALS[0]);
    pace.after(STEADY, now);
    let busy = Inspection {
        cpu_percent: Some(IDLE_CPU_PERCENT),
        ..STEADY
    };
    assert_eq!(pace.after(busy, now), INTERVALS[0]);
    let unread = Inspection {
        cpu_percent: None,
        ..STEADY
    };
    assert_eq!(pace.after(unread, now), INTERVALS[0]);
}

#[test]
fn input_in_the_focus_window_keeps_the_first_step() {
    let pace = InspectionPace::default();
    let typed = Instant::now();
    pace.saw_input(typed);
    assert_eq!(pace.after(STEADY, typed + FOCUS_WINDOW / 2), INTERVALS[0]);
    assert_eq!(
        pace.after(STEADY, typed + FOCUS_WINDOW - Duration::from_millis(1)),
        INTERVALS[0]
    );
    assert_eq!(pace.after(STEADY, typed + FOCUS_WINDOW), INTERVALS[1]);
}

#[test]
fn output_or_input_cuts_a_longer_wait_short() {
    // Output steps on from the first step; input keeps it there, for focus.
    for (wake, next) in [
        (
            (|pace: &InspectionPace| pace.saw_output()) as fn(&InspectionPace),
            INTERVALS[1],
        ),
        (|pace| pace.saw_input(Instant::now()), INTERVALS[0]),
    ] {
        let pace = Arc::new(InspectionPace::default());
        let long_ago = Instant::now() - FOCUS_WINDOW * 2;
        pace.after(STEADY, long_ago);
        let wait = pace.after(STEADY, long_ago);
        assert_eq!(wait, INTERVALS[2]);
        let waiting = {
            let pace = Arc::clone(&pace);
            thread::spawn(move || {
                let started = Instant::now();
                assert!(pace.wait(wait));
                started.elapsed()
            })
        };
        thread::sleep(Duration::from_millis(50));
        wake(&pace);
        let waited = waiting.join().unwrap();
        assert!(waited < INTERVALS[1], "{waited:?}");
        assert_eq!(pace.after(STEADY, Instant::now()), next);
    }
}

#[test]
fn a_wait_at_the_first_step_is_not_cut_short() {
    let pace = InspectionPace::default();
    pace.saw_output();
    pace.saw_input(Instant::now());
    let started = Instant::now();
    assert!(pace.wait(Duration::from_millis(100)));
    assert!(started.elapsed() >= Duration::from_millis(100));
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
