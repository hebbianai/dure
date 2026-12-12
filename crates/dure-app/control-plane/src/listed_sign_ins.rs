//! One answer for everybody who lists the accounts.
//!
//! Whether a login is signed in is asked of the provider's own CLI, a process
//! of its own per login, and on macOS of the Keychain too. People, agents and
//! scripts list the accounts many times a minute, so those who ask at the same
//! time share one question, and a login its provider confirmed stays signed in
//! for a moment. Recovery and a Run about to start decide on a fresh answer of
//! their own and never read these.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::time::Instant;

/// How long a confirmed login is listed as signed in without another question.
/// Any other answer is asked for each time: somebody may be signing in.
const CONFIRMED_FOR_MS: i64 = 60_000;

/// What the account listing learned about one login.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ListedSignIn {
    pub(crate) signed_in: Option<bool>,
    /// The provider itself says it is signed in. Without its answer, a stored
    /// credential is listed as signed in too.
    pub(crate) confirmed: bool,
    /// When its stored credential was last written.
    pub(crate) written_at_ms: Option<i64>,
}

impl ListedSignIn {
    pub(crate) const SIGNED_OUT: Self = Self {
        signed_in: Some(false),
        confirmed: false,
        written_at_ms: None,
    };
}

/// What the listing last learned about each login, by credential generation.
#[derive(Default)]
pub(crate) struct ListedSignIns(Mutex<HashMap<String, Arc<LoginAnswer>>>);

/// Held by the one who asks, so that others wait for the answer instead of
/// asking too.
type LoginAnswer = tokio::sync::Mutex<Option<Answer>>;

struct Answer {
    sign_in: ListedSignIn,
    /// When the one who asked looked, by the wall clock, so that a computer's
    /// sleep counts.
    observed_at_ms: i64,
    answered_at: Instant,
}

impl ListedSignIns {
    /// The login's sign-in at `observed_at_ms`: what `ask` says, or the answer
    /// that was already under way, or what its provider confirmed a moment
    /// ago if `earlier_counts`.
    pub(crate) async fn sign_in(
        &self,
        credential_generation: &str,
        observed_at_ms: i64,
        earlier_counts: impl FnOnce(&ListedSignIn) -> bool,
        ask: impl Future<Output = ListedSignIn>,
    ) -> ListedSignIn {
        let came_at = Instant::now();
        let login = Arc::clone(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(credential_generation.to_owned())
                .or_default(),
        );
        let mut last = login.lock().await;
        if let Some(answer) = last.as_ref() {
            let was_under_way = answer.answered_at > came_at;
            let still_confirmed = answer.sign_in.confirmed
                && (0..CONFIRMED_FOR_MS).contains(&(observed_at_ms - answer.observed_at_ms))
                && earlier_counts(&answer.sign_in);
            if was_under_way || still_confirmed {
                return answer.sign_in;
            }
        }
        let sign_in = ask.await;
        *last = Some(Answer {
            sign_in,
            observed_at_ms,
            answered_at: Instant::now(),
        });
        sign_in
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    const CONFIRMED: ListedSignIn = ListedSignIn {
        signed_in: Some(true),
        confirmed: true,
        written_at_ms: Some(0),
    };

    /// Answers after a second, and counts how often it was asked.
    struct Provider {
        sign_in: ListedSignIn,
        asked: AtomicUsize,
    }

    impl Provider {
        fn new(sign_in: ListedSignIn) -> Self {
            Self {
                sign_in,
                asked: AtomicUsize::new(0),
            }
        }

        async fn ask(&self) -> ListedSignIn {
            self.asked.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.sign_in
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_confirmed_login_is_asked_about_once_a_minute() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(CONFIRMED));
        let at = |login, at_ms| listed.sign_in(login, at_ms, |_| true, provider.ask());
        for at_ms in [0, 30_000, 59_999] {
            assert_eq!(at("a", at_ms).await, CONFIRMED);
        }
        assert_eq!(provider.asked(), 1);
        // Another login is another question.
        at("b", 0).await;
        assert_eq!(provider.asked(), 2);
        // The minute is over, here by a computer's sleep.
        at("a", 60_000).await;
        assert_eq!(provider.asked(), 3);
        // A clock set back says nothing about how long ago that was.
        at("a", 59_999).await;
        assert_eq!(provider.asked(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_can_refuse_what_was_confirmed_earlier() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(CONFIRMED));
        listed.sign_in("a", 0, |_| true, provider.ask()).await;
        let refuses = |earlier: &ListedSignIn| {
            assert_eq!(*earlier, CONFIRMED);
            false
        };
        listed.sign_in("a", 1, refuses, provider.ask()).await;
        assert_eq!(provider.asked(), 2);
        // Others go on with the answer that one got.
        listed.sign_in("a", 60_000, |_| true, provider.ask()).await;
        assert_eq!(provider.asked(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn any_other_answer_is_asked_for_each_time() {
        // The last is a stored credential its provider gave no answer for.
        for signed_in in [Some(false), None, Some(true)] {
            let answer = ListedSignIn {
                signed_in,
                ..ListedSignIn::default()
            };
            let (listed, provider) = (ListedSignIns::default(), Provider::new(answer));
            for _ in 0..3 {
                let sign_in = listed.sign_in("a", 0, |_| true, provider.ask()).await;
                assert_eq!(sign_in, answer);
            }
            assert_eq!(provider.asked(), 3, "{signed_in:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn those_who_ask_while_a_question_is_under_way_share_its_answer() {
        let (listed, provider) = (
            ListedSignIns::default(),
            Provider::new(ListedSignIn::SIGNED_OUT),
        );
        let began = Instant::now();
        let all = (0..12).map(|caller| {
            let (listed, provider) = (&listed, &provider);
            async move {
                tokio::time::sleep(Duration::from_millis(caller * 80)).await;
                listed.sign_in("a", 0, |_| false, provider.ask()).await
            }
        });
        let answers = futures_util::future::join_all(all).await;
        assert!(
            answers
                .iter()
                .all(|answer| *answer == ListedSignIn::SIGNED_OUT)
        );
        assert_eq!(provider.asked(), 1);
        // Nobody waited longer than the one who asked.
        assert_eq!(began.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_who_leaves_takes_no_answer_along() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(CONFIRMED));
        let left = tokio::time::timeout(
            Duration::from_millis(500),
            listed.sign_in("a", 0, |_| true, provider.ask()),
        );
        assert!(left.await.is_err());
        let stayed = listed.sign_in("a", 0, |_| true, provider.ask()).await;
        assert_eq!(stayed, CONFIRMED);
        assert_eq!(provider.asked(), 2);
    }
}
