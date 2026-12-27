//! The one way a test of this crate changes an environment variable.
//!
//! The environment belongs to the whole process, and the tests run in parallel
//! threads of one process. Prefer passing the value to the code under test;
//! this is for code that can only read it from the environment. `clippy.toml`
//! refuses a direct change.

use std::ffi::{OsStr, OsString};
use std::sync::{Mutex, MutexGuard};

static LOCK: Mutex<()> = Mutex::new(());

/// `path`, written as on Unix, as an absolute path of this system.
pub(crate) fn absolute(path: &str) -> String {
    if cfg!(windows) {
        format!("C:{path}")
    } else {
        path.to_owned()
    }
}

/// Environment variables set for one test. Dropping it restores their earlier
/// values and then lets the next test change the environment. A test that
/// needs several variables sets them in one call: a second guard in the same
/// thread would wait for the first one forever.
#[must_use]
pub(crate) struct TestEnvironment {
    previous: Vec<(&'static str, Option<OsString>)>,
    _lock: MutexGuard<'static, ()>,
}

impl TestEnvironment {
    pub(crate) fn set<V: AsRef<OsStr>, const N: usize>(variables: [(&'static str, V); N]) -> Self {
        // A failed test restores the environment too, so its poison says nothing.
        let lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut environment = Self {
            previous: Vec::with_capacity(N),
            _lock: lock,
        };
        for (key, value) in variables {
            environment.previous.push((key, std::env::var_os(key)));
            change(key, Some(value.as_ref()));
        }
        environment
    }
}

impl Drop for TestEnvironment {
    fn drop(&mut self) {
        for (key, value) in self.previous.iter().rev() {
            change(key, value.as_deref());
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "only called under the lock")]
fn change(key: &str, value: Option<&OsStr>) {
    match value {
        Some(value) => std::env::set_var(key, value),
        None => std::env::remove_var(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_test_restores_the_variables_it_changed() {
        // No other test reads these two.
        const PRESENT: &str = "DURE_TEST_ENVIRONMENT_PRESENT";
        const ABSENT: &str = "DURE_TEST_ENVIRONMENT_ABSENT";
        let values = || [PRESENT, ABSENT].map(std::env::var_os);
        {
            let _lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            change(PRESENT, Some(OsStr::new("before")));
        }

        let failed = std::thread::spawn(move || {
            let _environment = TestEnvironment::set([(PRESENT, "during"), (ABSENT, "during")]);
            assert_eq!(values(), [Some("during".into()), Some("during".into())]);
            panic!("the test fails while it holds the environment");
        })
        .join();

        assert_eq!(
            failed.unwrap_err().downcast_ref::<&str>(),
            Some(&"the test fails while it holds the environment"),
        );
        // The lock is free again, although its holder failed.
        let next = TestEnvironment::set([(ABSENT, "next")]);
        assert_eq!(values(), [Some("before".into()), Some("next".into())]);
        drop(next);
        assert_eq!(values(), [Some("before".into()), None]);
    }
}
