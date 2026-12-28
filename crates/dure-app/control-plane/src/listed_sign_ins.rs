//! One answer for everybody who lists the accounts.
//!
//! Whether a login is signed in is asked of the provider's own CLI, a process
//! of its own per login, and on macOS of the Keychain too. People, agents and
//! scripts list the accounts many times a minute, so those who ask at the same
//! time share one question, and a login its provider confirmed stays signed in
//! for a moment. After that moment only the stored credential is read, which
//! is cheap. While it is the one the provider confirmed, still stored and
//! written at the same time, the confirmation stands for a while longer: a
//! sign-in, a sign-out and a renewed token all write it. A login whose
//! refresh token ends without a write is listed as signed in until then too,
//! at most [`UNCHANGED_FOR_MS`] after its provider confirmed it. Recovery and
//! a Run about to start decide on a fresh answer of their own and never read
//! these.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::time::Instant;

use crate::provider_login_observation::{LoginSignedOutV1, StoredLoginV1};

/// How long a confirmed login is listed as signed in without another look.
/// Any other answer is asked for each time: somebody may be signing in.
const CONFIRMED_FOR_MS: i64 = 60_000;
/// How long a confirmation stands while the login's stored credential is
/// unchanged, before its provider is asked again.
const UNCHANGED_FOR_MS: i64 = 10 * 60_000;
/// Within this window before a sign-in ends, check the stored credential's
/// write time on each read so re-signing in refreshes the expiry immediately.
const EXPIRING_SOON_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// What the account listing learned about one login.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ListedSignIn {
    pub(crate) signed_in: Option<bool>,
    /// The provider itself says it is signed in. Without its answer, a stored
    /// credential is listed as signed in too.
    pub(crate) confirmed: bool,
    /// When its stored credential was last written.
    pub(crate) written_at_ms: Option<i64>,
    /// When and how the login was seen signed out, if known.
    pub(crate) signed_out: Option<LoginSignedOutV1>,
    /// When the provider says this sign-in ends (epoch ms), if known.
    pub(crate) login_expires_at_ms: Option<i64>,
}

impl ListedSignIn {
    #[cfg(test)]
    pub(crate) const SIGNED_OUT: Self = Self {
        signed_in: Some(false),
        confirmed: false,
        written_at_ms: None,
        signed_out: None,
        login_expires_at_ms: None,
    };

    pub(crate) fn signed_out(detail: Option<LoginSignedOutV1>) -> Self {
        Self {
            signed_in: Some(false),
            confirmed: false,
            written_at_ms: None,
            signed_out: detail,
            login_expires_at_ms: None,
        }
    }
}

/// What the listing last learned about each login, by credential generation.
#[derive(Default)]
pub(crate) struct ListedSignIns(Mutex<HashMap<String, Arc<LoginAnswer>>>);

/// Held by the one who asks, so that others wait for the answer instead of
/// asking too.
type LoginAnswer = tokio::sync::Mutex<Option<Answer>>;

struct Answer {
    sign_in: ListedSignIn,
    /// When its provider answered, by the wall clock, so that a computer's
    /// sleep counts.
    asked_at_ms: i64,
    /// When the listing last looked: the provider's answer, or the stored
    /// credential found unchanged since.
    looked_at_ms: i64,
    answered_at: Instant,
}

/// Whether `since_ms` before `at_ms` is less than `for_ms` ago. A clock set
/// back says nothing about how long ago that was.
fn within(at_ms: i64, since_ms: i64, for_ms: i64) -> bool {
    (0..for_ms).contains(&(at_ms - since_ms))
}

/// Whether `stored` is still the credential `sign_in` was confirmed with, by
/// a write time that covers every store the provider reads it from.
fn unchanged(sign_in: &ListedSignIn, stored: &StoredLoginV1) -> bool {
    stored.present == Some(true)
        && stored.covers_every_store
        && stored.written_at_ms.is_some()
        && stored.written_at_ms == sign_in.written_at_ms
}

/// Whether `stored` is still present but has no complete write time to tell if
/// it changed since confirmation.
fn uncomparable(stored: &StoredLoginV1) -> bool {
    stored.present == Some(true) && (!stored.covers_every_store || stored.written_at_ms.is_none())
}

impl ListedSignIns {
    /// The login's sign-in at `observed_at_ms`: what `ask` says of the
    /// `stored` credential, or the answer that was already under way. If
    /// `earlier_counts`, also what its provider confirmed a moment ago, or a
    /// while ago when the stored credential is unchanged since.
    pub(crate) async fn sign_in<Ask>(
        &self,
        credential_generation: &str,
        observed_at_ms: i64,
        earlier_counts: impl FnOnce(&ListedSignIn) -> bool,
        stored: impl Future<Output = StoredLoginV1>,
        ask: impl FnOnce(StoredLoginV1) -> Ask,
    ) -> ListedSignIn
    where
        Ask: Future<Output = ListedSignIn>,
    {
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
            && answer.answered_at > came_at
        {
            return answer.sign_in;
        }
        let confirmed = last
            .as_ref()
            .filter(|answer| {
                answer.sign_in.confirmed
                    && answer
                        .sign_in
                        .login_expires_at_ms
                        .is_none_or(|expires_at_ms| expires_at_ms > observed_at_ms)
                    && earlier_counts(&answer.sign_in)
            })
            .map(|answer| (answer.sign_in, answer.asked_at_ms, answer.looked_at_ms));
        // A confirmation stands at most UNCHANGED_FOR_MS after its provider
        // gave it.
        let confirmed = confirmed
            .filter(|(_, asked_at_ms, _)| within(observed_at_ms, *asked_at_ms, UNCHANGED_FOR_MS));
        let expiring_soon = confirmed.is_some_and(|(sign_in, _, _)| {
            sign_in
                .login_expires_at_ms
                .is_some_and(|expires_at_ms| expires_at_ms - observed_at_ms <= EXPIRING_SOON_MS)
        });
        if let Some((sign_in, _, looked_at_ms)) = confirmed
            && !(expiring_soon && sign_in.written_at_ms.is_some())
            && within(observed_at_ms, looked_at_ms, CONFIRMED_FOR_MS)
        {
            return sign_in;
        }
        let stored = stored.await;
        if let Some((sign_in, _, looked_at_ms)) = confirmed
            && let Some(answer) = last.as_mut()
        {
            if unchanged(&sign_in, &stored) {
                // Not a new answer: those who wait still weigh it themselves.
                answer.looked_at_ms = observed_at_ms;
                return sign_in;
            }
            if expiring_soon
                && uncomparable(&stored)
                && within(observed_at_ms, looked_at_ms, CONFIRMED_FOR_MS)
            {
                return sign_in;
            }
        }
        let sign_in = ask(stored).await;
        *last = Some(Answer {
            sign_in,
            asked_at_ms: observed_at_ms,
            looked_at_ms: observed_at_ms,
            answered_at: Instant::now(),
        });
        sign_in
    }

    /// Returns a freshly cached confirmed login's `login_expires_at_ms` without
    /// spawning the provider, or `None` when no recent confirmation is held.
    pub(crate) async fn cached_login_expires_at_ms(
        &self,
        credential_generation: &str,
        observed_at_ms: i64,
    ) -> Option<Option<i64>> {
        let login = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(credential_generation)
            .cloned()?;
        let last = login.lock().await;
        let answer = last.as_ref()?;
        (answer.sign_in.confirmed
            && within(observed_at_ms, answer.asked_at_ms, UNCHANGED_FOR_MS)
            && answer
                .sign_in
                .login_expires_at_ms
                .is_none_or(|expires_at_ms| expires_at_ms > observed_at_ms))
        .then_some(answer.sign_in.login_expires_at_ms)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    const CONFIRMED: ListedSignIn = ListedSignIn {
        signed_in: Some(true),
        confirmed: true,
        written_at_ms: Some(0),
        signed_out: None,
        login_expires_at_ms: None,
    };

    /// A stored credential whose write time is unknown, so nothing can tell
    /// whether it changed.
    async fn uncompared() -> StoredLoginV1 {
        StoredLoginV1 {
            present: Some(true),
            written_at_ms: None,
            covers_every_store: true,
        }
    }

    /// The stored credential as the listing reads it, counting the reads.
    struct Store {
        stored: Mutex<StoredLoginV1>,
        read: AtomicUsize,
    }

    impl Store {
        /// The credential CONFIRMED was confirmed with.
        fn confirmed() -> Self {
            Self {
                stored: Mutex::new(StoredLoginV1 {
                    present: Some(true),
                    written_at_ms: CONFIRMED.written_at_ms,
                    covers_every_store: true,
                }),
                read: AtomicUsize::new(0),
            }
        }

        async fn read(&self) -> StoredLoginV1 {
            self.read.fetch_add(1, Ordering::SeqCst);
            *self.stored.lock().unwrap()
        }

        fn becomes(&self, stored: StoredLoginV1) {
            *self.stored.lock().unwrap() = stored;
        }

        fn reads(&self) -> usize {
            self.read.load(Ordering::SeqCst)
        }
    }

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
    async fn without_a_credential_to_compare_a_confirmed_login_is_asked_about_once_a_minute() {
        let (listed, provider) = (ListedSignIns::default(), Provider::new(CONFIRMED));
        let at =
            |login, at_ms| listed.sign_in(login, at_ms, |_| true, uncompared(), |_| provider.ask());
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
        let ask = |_| provider.ask();
        listed.sign_in("a", 0, |_| true, uncompared(), ask).await;
        let refuses = |earlier: &ListedSignIn| {
            assert_eq!(*earlier, CONFIRMED);
            false
        };
        listed.sign_in("a", 1, refuses, uncompared(), ask).await;
        assert_eq!(provider.asked(), 2);
        // Others go on with the answer that one got.
        listed
            .sign_in("a", 60_000, |_| true, uncompared(), ask)
            .await;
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
                let sign_in = listed
                    .sign_in("a", 0, |_| true, uncompared(), |_| provider.ask())
                    .await;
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
                listed
                    .sign_in("a", 0, |_| false, uncompared(), |_| provider.ask())
                    .await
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
            listed.sign_in("a", 0, |_| true, uncompared(), |_| provider.ask()),
        );
        assert!(left.await.is_err());
        let stayed = listed
            .sign_in("a", 0, |_| true, uncompared(), |_| provider.ask())
            .await;
        assert_eq!(stayed, CONFIRMED);
        assert_eq!(provider.asked(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_confirmation_stands_while_the_stored_credential_is_unchanged() {
        let (listed, provider, store) = (
            ListedSignIns::default(),
            Provider::new(CONFIRMED),
            Store::confirmed(),
        );
        let at = |at_ms| listed.sign_in("a", at_ms, |_| true, store.read(), |_| provider.ask());
        assert_eq!(at(0).await, CONFIRMED);
        assert_eq!((provider.asked(), store.reads()), (1, 1));
        // Within the minute nothing is read at all.
        at(59_999).await;
        assert_eq!((provider.asked(), store.reads()), (1, 1));
        // After it, the stored credential is read, once a minute, and the
        // provider is not asked while it is unchanged.
        for at_ms in [60_000, 90_000, 120_000, 599_999] {
            assert_eq!(at(at_ms).await, CONFIRMED);
        }
        assert_eq!((provider.asked(), store.reads()), (1, 4));
        // Ten minutes after the provider confirmed it, it is asked again.
        at(600_000).await;
        assert_eq!((provider.asked(), store.reads()), (2, 5));
    }

    #[tokio::test(start_paused = true)]
    async fn a_credential_written_again_removed_or_only_partly_seen_is_asked_about() {
        for changed in [
            // Signed in again, or a token renewed.
            StoredLoginV1 {
                present: Some(true),
                written_at_ms: Some(5),
                covers_every_store: true,
            },
            // Signed out.
            StoredLoginV1 {
                present: Some(false),
                written_at_ms: None,
                covers_every_store: true,
            },
            // A credential file beside a Keychain login Claude Code reads
            // first: its write time says nothing of the Keychain's.
            StoredLoginV1 {
                present: Some(true),
                written_at_ms: CONFIRMED.written_at_ms,
                covers_every_store: false,
            },
        ] {
            let (listed, provider, store) = (
                ListedSignIns::default(),
                Provider::new(CONFIRMED),
                Store::confirmed(),
            );
            let at = |at_ms| listed.sign_in("a", at_ms, |_| true, store.read(), |_| provider.ask());
            at(0).await;
            store.becomes(changed);
            at(60_000).await;
            assert_eq!(provider.asked(), 2, "{changed:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_caller_waiting_on_an_unchanged_credential_still_weighs_the_confirmation() {
        let (listed, provider, store) = (
            ListedSignIns::default(),
            Provider::new(CONFIRMED),
            Store::confirmed(),
        );
        listed
            .sign_in("a", 0, |_| true, store.read(), |_| provider.ask())
            .await;
        let slow_read = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            store.read().await
        };
        let reuses = listed.sign_in("a", 60_000, |_| true, slow_read, |_| provider.ask());
        // It comes while the stored credential is read, with a report that
        // refuses the earlier confirmation.
        let refuses = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            listed
                .sign_in("a", 60_000, |_| false, store.read(), |_| provider.ask())
                .await
        };
        let (reused, _) = tokio::join!(reuses, refuses);
        assert_eq!(reused, CONFIRMED);
        assert_eq!(provider.asked(), 2, "the one who refuses asks");
    }

    #[tokio::test(start_paused = true)]
    async fn a_confirmation_expires_once_its_login_end_passes() {
        let expiring = ListedSignIn {
            login_expires_at_ms: Some(15_000),
            ..CONFIRMED
        };
        let (listed, provider) = (ListedSignIns::default(), Provider::new(expiring));
        let ask = |_| provider.ask();
        assert_eq!(
            listed.sign_in("a", 0, |_| true, uncompared(), ask).await,
            expiring
        );
        assert_eq!(
            listed
                .sign_in("a", 14_999, |_| true, uncompared(), ask)
                .await,
            expiring
        );
        assert_eq!(provider.asked(), 1);
        // Once the sign-in's end arrives, ask the provider again even within the minute.
        listed
            .sign_in("a", 15_000, |_| true, uncompared(), ask)
            .await;
        assert_eq!(provider.asked(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn an_expiring_confirmation_rechecks_the_store_so_re_sign_in_refreshes_at_once() {
        let expiring = ListedSignIn {
            login_expires_at_ms: Some(3 * 24 * 60 * 60 * 1000),
            ..CONFIRMED
        };
        let (listed, provider, store) = (
            ListedSignIns::default(),
            Provider::new(expiring),
            Store::confirmed(),
        );
        let at = |at_ms| listed.sign_in("a", at_ms, |_| true, store.read(), |_| provider.ask());
        assert_eq!(at(0).await, expiring);
        assert_eq!((provider.asked(), store.reads()), (1, 1));
        // Still unchanged within the minute: checks the store, does not re-ask the provider.
        assert_eq!(at(10_000).await, expiring);
        assert_eq!((provider.asked(), store.reads()), (1, 2));
        // User signs in again within the minute: new write time triggers an immediate re-ask.
        store.becomes(StoredLoginV1 {
            present: Some(true),
            written_at_ms: Some(15_000),
            covers_every_store: true,
        });
        at(20_000).await;
        assert_eq!((provider.asked(), store.reads()), (2, 3));
    }

    #[tokio::test(start_paused = true)]
    async fn cached_login_expires_at_returns_confirmed_future_expiry_until_stale_or_expired() {
        let expiring = ListedSignIn {
            login_expires_at_ms: Some(120_000),
            ..CONFIRMED
        };
        let (listed, provider, store) = (
            ListedSignIns::default(),
            Provider::new(expiring),
            Store::confirmed(),
        );
        assert_eq!(listed.cached_login_expires_at_ms("a", 0).await, None);
        listed
            .sign_in("a", 0, |_| true, store.read(), |_| provider.ask())
            .await;
        assert_eq!(
            listed.cached_login_expires_at_ms("a", 10_000).await,
            Some(Some(120_000))
        );
        // Once the sign-in's end arrives, the cached value is no longer fresh.
        assert_eq!(listed.cached_login_expires_at_ms("a", 120_000).await, None);
    }
}
