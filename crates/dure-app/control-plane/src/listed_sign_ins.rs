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
}
