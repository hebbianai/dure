use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::observation::StoredLoginV1;
use crate::sign_ins::{ListedSignIn, ListedSignIns};
use tokio::time::Instant;

impl ListedSignIn {
    const SIGNED_OUT: Self = Self {
        signed_in: Some(false),
        confirmed: false,
        written_at_ms: None,
        signed_out: None,
        login_expires_at_ms: None,
    };
}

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
