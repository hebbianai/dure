use super::*;

/// A wait ends as soon as the organization stores something, and not
/// before, unless its time is up.
#[test]
fn a_wait_ends_when_something_is_stored() {
    let wake = Arc::new(Wake::default());
    let seen = wake.count();
    let started = std::time::Instant::now();
    wake.wait_past(seen, Duration::from_millis(30));
    assert!(started.elapsed() >= Duration::from_millis(30));

    let rising = Arc::clone(&wake);
    let riser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        rising.rise();
    });
    let started = std::time::Instant::now();
    wake.wait_past(seen, Duration::from_secs(30));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(wake.count(), seen + 1);
    riser.join().unwrap();
}
