//! Processes a test provider starts and publishes, which can outlive it.

use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, exact_local_process_generation,
    probe_local_process_generation,
};
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

/// A provider that first starts a child in a POSIX session of its own, as a
/// background shell's detached watch loop is, and publishes the child's pid
/// once it is there. The child holds no terminal. Both run while `hold` exists,
/// a file or the test's state folder, so no stop outlasts them and neither
/// outlives the test, even one that fails before it knows the child.
pub fn detaching_provider(published: &std::path::Path, hold: &std::path::Path) -> Vec<String> {
    const SCRIPT: &str = "import os, sys, time\n\
        if os.fork() == 0:\n    \
            os.setsid()\n    \
            null = os.open('/dev/null', os.O_RDWR)\n    \
            for descriptor in (0, 1, 2):\n        \
                os.dup2(null, descriptor)\n    \
            with open(sys.argv[1], 'w') as out:\n        \
                out.write(str(os.getpid()) + '\\n')\n\
        while os.path.exists(sys.argv[2]):\n    \
            time.sleep(0.02)\n";
    vec![
        python3(),
        "-I".into(),
        "-c".into(),
        SCRIPT.into(),
        published.to_string_lossy().into_owned(),
        hold.to_string_lossy().into_owned(),
    ]
}

/// A process a provider published. It ends with the test, whether the test
/// passes or panics, so a failure never leaves it running.
pub struct PublishedProcess(pub ProcessDescriptor);

impl PublishedProcess {
    /// The process whose pid a provider writes to `path`, read once its line
    /// is complete.
    pub fn wait_for(path: &std::path::Path, within: Duration) -> Self {
        let deadline = Instant::now() + within;
        loop {
            if let Some(process_id) = fs::read_to_string(path).ok().and_then(|contents| {
                contents
                    .strip_suffix('\n')
                    .and_then(|line| line.parse().ok())
            }) {
                return Self(exact_local_process_generation(process_id).unwrap());
            }
            assert!(
                Instant::now() < deadline,
                "the provider did not publish its child's pid"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for PublishedProcess {
    /// Never asserts: it may run while a failing test unwinds.
    fn drop(&mut self) {
        let live = matches!(
            probe_local_process_generation(&self.0),
            Ok(LocalProcessGenerationStatus::Live)
        );
        if let (true, Ok(process_id)) = (live, i32::try_from(self.0.process_id)) {
            // SAFETY: the exact fixture generation the provider published was
            // revalidated just above.
            unsafe {
                libc::kill(process_id, libc::SIGKILL);
            }
        }
    }
}

/// The python3 on `PATH`, for providers that need system calls a shell lacks.
pub fn python3() -> String {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join("python3"))
        .find(|candidate| candidate.is_file())
        .expect("this test runs its provider with python3")
        .to_string_lossy()
        .into_owned()
}
