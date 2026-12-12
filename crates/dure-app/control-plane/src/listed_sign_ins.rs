//! One answer for everybody who lists the accounts.
//!
//! Whether a login is signed in is asked of the provider's own CLI, a process
//! of its own per login, and on macOS of the Keychain too. People, agents and
//! scripts list the accounts many times a minute, so those who ask at the same
//! time share one question, and a login found signed in stays so for a moment.
//! Recovery decides on a fresh answer of its own and never reads these.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::time::{Duration, Instant};

/// How long a login found signed in is listed so without another question. A
/// login found signed out is asked about each time: somebody is signing in.
const SIGNED_IN_FOR: Duration = Duration::from_secs(60);

/// What the listing last learned about each login, by credential generation.
#[derive(Default)]
pub(crate) struct ListedSignIns(Mutex<HashMap<String, Arc<LoginAnswer>>>);

/// Held by the one who asks, so that others wait for the answer instead of
/// asking too.
type LoginAnswer = tokio::sync::Mutex<Option<Answer>>;

struct Answer {
    asked_at: Instant,
    signed_in: Option<bool>,
}

impl ListedSignIns {
    /// Whether the login is signed in: what `ask` says, or what it said to
    /// somebody else since this caller came, or that it was signed in a
    /// moment ago.
    pub(crate) async fn signed_in(
        &self,
        credential_generation: &str,
        ask: impl Future<Output = Option<bool>>,
    ) -> Option<bool> {
        let came_at = Instant::now();
        let login = Arc::clone(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(credential_generation.to_owned())
                .or_default(),
        );
        let mut last = login.lock().await;
        if let Some(answer) = last.as_ref()
            && (answer.asked_at >= came_at
                || (answer.signed_in == Some(true) && answer.asked_at.elapsed() < SIGNED_IN_FOR))
        {
            return answer.signed_in;
        }
        let asked_at = Instant::now();
        let signed_in = ask.await;
        *last = Some(Answer {
            asked_at,
            signed_in,
        });
        signed_in
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Answers after a second, and counts how often it was asked.
    struct Provider {
        signed_in: Option<bool>,
        asked: AtomicUsize,
    }

    impl Provider {
        fn new(signed_in: Option<bool>) -> Self {
            Self {
                signed_in,
                asked: AtomicUsize::new(0),
            }
        }

        async fn ask(&self) -> Option<bool> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.signed_in
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_found_signed_in_is_asked_about_once_a_minute() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(Some(true)));
        for _ in 0..5 {
            assert_eq!(listed.signed_in("a", provider.ask()).await, Some(true));
        }
        assert_eq!(provider.asked(), 1);
        // Another login is another question.
        listed.signed_in("b", provider.ask()).await;
        assert_eq!(provider.asked(), 2);

        tokio::time::advance(SIGNED_IN_FOR).await;
        listed.signed_in("a", provider.ask()).await;
        assert_eq!(provider.asked(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_not_found_signed_in_is_asked_about_each_time() {
        for signed_in in [Some(false), None] {
            let (listed, provider) = (ListedSignIns::default(), Provider::new(signed_in));
            for _ in 0..3 {
                assert_eq!(listed.signed_in("a", provider.ask()).await, signed_in);
            }
            assert_eq!(provider.asked(), 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn those_who_ask_together_share_one_question() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(Some(false)));
        let all = (0..12).map(|_| listed.signed_in("a", provider.ask()));
        let answers = futures_util::future::join_all(all).await;
        assert!(answers.iter().all(|answer| *answer == Some(false)));
        assert_eq!(provider.asked(), 1);

        // Nobody gets an answer to a question asked before they came.
        let late = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            listed.signed_in("a", provider.ask()).await
        };
        tokio::join!(listed.signed_in("a", provider.ask()), late);
        assert_eq!(provider.asked(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_who_leaves_takes_no_answer_along() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(Some(true)));
        let left = tokio::time::timeout(
            Duration::from_millis(500),
            listed.signed_in("a", provider.ask()),
        );
        assert!(left.await.is_err());
        assert_eq!(listed.signed_in("a", provider.ask()).await, Some(true));
        assert_eq!(provider.asked(), 2);
    }
}
