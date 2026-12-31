use super::*;

fn current(at: u64, used: f64, reset: u64) -> UsageWindowV1 {
    UsageWindowV1 {
        captured_at_ms: at as i64 * 1000,
        used_percent: used,
        resets_at_ms: Some(reset as i64 * 1000),
    }
}

fn comparison(window: Window, at: u64, used: f64, reset: u64) -> UsageComparison {
    let mut sample = UsageComparison::default();
    sample.add(window, at, used, Some(reset));
    sample
}

#[test]
fn pace_requires_one_hour_or_six_even_for_unchanged_usage() {
    for (window, minimum) in [(Window::FiveHour, HOUR), (Window::Weekly, 6 * HOUR)] {
        for span in [600, minimum - 1, minimum, minimum + 1] {
            let now = span + 10;
            let reset = now + HOUR;
            let mut history = BTreeMap::new();
            let mut observe = |at| {
                History::observe(
                    &mut history,
                    "a",
                    Some(1),
                    comparison(window.clone(), at, 30.0, reset),
                )
            };
            let first = comparison(window.clone(), 10, 30.0, reset);
            assert!(observe(10).is_empty());
            let from_owner = observe(now);
            for points in [first, from_owner] {
                let latest = current(now, 30.0, reset);
                assert_eq!(
                    points.project(&window, latest, latest.captured_at_ms),
                    (span >= minimum).then_some(70.0)
                );
            }
        }
    }
}

#[test]
fn pace_rechecks_group_reset_order_percentage_and_freshness() {
    let key = Window::Group {
        group: "Gemini".into(),
        window: "5h".into(),
    };
    let at = 2 * HOUR;
    let reset = 4 * HOUR;
    let now = at as i64 * 1000;
    let first = comparison(key.clone(), HOUR, 20.0, reset);
    let project = |window| first.group("Gemini", "5h", window, now);
    // 40% now, 20 points per hour, another two hours to reset.
    let latest = current(at, 40.0, reset);
    assert_eq!(project(latest), Some(20.0));
    assert_eq!(project(current(at, 50.0, reset)), Some(-10.0));
    assert!(project(current(at, 40.0, reset + 3)).is_some());
    assert_eq!(project(current(at, 40.0, reset + 60)), None);
    assert_eq!(project(current(at, 19.0, reset)), None);
    assert_eq!(project(current(HOUR, 40.0, reset)), None);
    assert_eq!(first.group("Other", "5h", latest, now), None);
    assert_eq!(first.group("Gemini", "weekly", latest, now), None);
    assert_eq!(first.five_hour(latest, now), None);
    assert_eq!(first.project(&key, latest, now + 1_800_001), None);
    assert_eq!(first.project(&key, latest, now - 1), None);
    let old = comparison(Window::Weekly, 0, 10.0, 2 * DAY);
    assert_eq!(
        old.weekly(current(DAY + 1, 20.0, 2 * DAY), (DAY + 1) as i64 * 1000),
        None
    );
}

#[test]
fn pace_starts_over_on_an_identity_change_missing_login_reset_or_decrease() {
    let mut history = BTreeMap::new();
    let mut observe = |login, hour, used, reset| {
        History::observe(
            &mut history,
            "a",
            login,
            comparison(Window::Weekly, hour * HOUR, used, reset * DAY),
        )
    };
    assert!(observe(Some(1), 1, 5.0, 7).is_empty());
    assert!(!observe(Some(1), 8, 10.0, 7).is_empty());
    assert!(observe(Some(2), 15, 15.0, 7).is_empty());
    assert!(observe(None, 22, 16.0, 7).is_empty());
    assert!(observe(Some(2), 29, 18.0, 7).is_empty());
    assert!(observe(Some(2), 36, 20.0, 8).is_empty());
    assert!(observe(Some(2), 43, 8.0, 8).is_empty());
    assert!(!observe(Some(2), 50, 12.0, 8).is_empty());
}

#[test]
fn pace_coalesces_frequent_observations_and_keeps_only_a_day() {
    let mut histories = BTreeMap::new();
    for at in (1..(2 * DAY)).step_by(45) {
        let reading = comparison(Window::Weekly, at, 15.0, 7 * DAY);
        let first = History::observe(&mut histories, "a", Some(1), reading);
        if at > DAY {
            let oldest = first.0[0].1.captured_at;
            assert!((DAY - BUCKET..=DAY).contains(&(at - oldest)));
        }
    }
    let points = &histories["a"].windows[&Window::Weekly];
    assert!(points.len() as u64 <= DAY / BUCKET + 2);
}

#[test]
fn pace_measures_a_day_between_readings_even_when_read_later() {
    let first = comparison(Window::Weekly, 1, 30.0, 2 * DAY);
    let latest = current(DAY, 30.0, 2 * DAY);
    assert_eq!(first.weekly(latest, (DAY + 600) as i64 * 1000), Some(70.0));
}
