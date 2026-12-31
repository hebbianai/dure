use std::process::Command;

/// Only the Hosts started by this one test get the oversized fixture.
pub fn with_extended_manifest(test: &str, run: impl FnOnce()) {
    const EXTENDED: &str = "HMUX_RUNTIME_TEST_EXTENDED_MANIFEST";
    if std::env::var_os(EXTENDED).is_some() {
        return run();
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--include-ignored", "--exact", test, "--nocapture"])
        .env(EXTENDED, "1")
        .status()
        .unwrap();
    assert!(status.success());
}

/// Stop the session with the current client if the peer check failed.
pub struct StopOnDrop<F: FnOnce()>(pub Option<F>);

impl<F: FnOnce()> Drop for StopOnDrop<F> {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop();
        }
    }
}
