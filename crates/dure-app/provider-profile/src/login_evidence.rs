//! Memory belongs to one execution host. No prompt, launch plan, credential,
//! or usage value is kept here. A catalog by itself proves no sign-in.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dure_app::{AgentExecutionProfileV1, ProviderIdV1};
use serde_json::Value;
use tokio::sync::watch;

const TEN_MINUTES: i64 = 10 * 60 * 1000;
const MODEL_LIST_LIFETIME: i64 = 24 * 60 * 60 * 1000;

fn recent(at: i64, now: i64) -> bool {
    (0..TEN_MINUTES).contains(&now.saturating_sub(at))
}

/// A file set identifies a managed profile, not the person signed in.
/// It can preserve a model hint, never proof of access.
#[derive(Clone, PartialEq, Eq)]
pub enum ModelOwner {
    AccountGroup(String),
    ManagedFiles(Vec<std::ffi::OsString>),
}

/// An older answer can still suggest a model. Its omissions cannot rule one out.
#[derive(Debug, PartialEq)]
pub enum ModelList {
    Current(Value),
    Refreshing(Value),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pub provider: ProviderIdV1,
    pub profile: AgentExecutionProfileV1,
    pub account: Option<String>,
    pub model_owner: Option<ModelOwner>,
    pub paid: bool,
    pub written: Option<i64>,
}

impl Identity {
    fn matches(&self, provider: &ProviderIdV1, profile: &AgentExecutionProfileV1) -> bool {
        &self.provider == provider
            && match (&self.profile, profile) {
                (
                    AgentExecutionProfileV1::CredentialReference {
                        credential_generation: Some(a),
                        ..
                    },
                    AgentExecutionProfileV1::CredentialReference {
                        credential_generation: Some(b),
                        ..
                    },
                ) => a == b,
                _ => self.profile.reference_id() == profile.reference_id(),
            }
    }

    fn renewed_from(&self, old: &Self) -> bool {
        self.provider == old.provider
            && self.profile == old.profile
            && self.account == old.account
            && self.paid == old.paid
            && self
                .written
                .zip(old.written)
                .is_some_and(|(new, old)| new > old)
            && self.model_owner == old.model_owner
            && match &self.model_owner {
                Some(ModelOwner::AccountGroup(pair)) => !pair.is_empty(),
                Some(ModelOwner::ManagedFiles(files)) => {
                    !files.is_empty()
                        && matches!(
                            &self.profile,
                            AgentExecutionProfileV1::CredentialReference { credential_generation: Some(generation), .. }
                                if !generation.is_empty()
                        )
                }
                None => false,
            }
    }

    fn identified(&self) -> bool {
        self.account.is_some() || self.profile.reference_id().is_some()
    }
}

type ResultOfCheck = Result<bool, Value>;
type Answer = watch::Receiver<Option<ResultOfCheck>>;

#[derive(Default)]
struct Facts {
    confirmed: Option<i64>,
    expires_at_ms: Option<i64>,
    models: Option<(i64, Value)>,
    hint_only: bool,
    listing: Option<watch::Receiver<()>>,
    asking: Option<Answer>,
    invalidated: bool,
    touched: i64,
}

impl Facts {
    /// Only a successful list read starts another day of reuse.
    fn expire_models(&mut self, now: i64) {
        if self
            .models
            .as_ref()
            .is_some_and(|(at, _)| now.saturating_sub(*at) >= MODEL_LIST_LIFETIME)
        {
            self.models = None;
            self.hint_only = false;
        }
    }
}

pub struct Login {
    pub identity: Identity,
    after: Option<i64>,
    facts: Mutex<Facts>,
}

impl Login {
    fn lock(&self) -> MutexGuard<'_, Facts> {
        self.facts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Any waiter or late reply still holds this exact entry. Fence it
    /// before publishing its replacement, including its model list.
    fn invalidate(&self) -> Facts {
        std::mem::replace(
            &mut *self.lock(),
            Facts {
                invalidated: true,
                ..Facts::default()
            },
        )
    }

    pub fn accepts(&self, at: i64, now: i64) -> bool {
        self.identity.identified()
            && recent(at, now)
            && self.after.is_none_or(|changed| changed < at)
            && self.identity.written.is_none_or(|written| written <= at)
    }

    pub fn confirm(&self, at: i64, now: i64) {
        if self.accepts(at, now) {
            let mut facts = self.lock();
            if !facts.invalidated {
                facts.confirmed = facts.confirmed.max(Some(at));
            }
        }
    }

    pub fn invalidated(&self) -> bool {
        self.lock().invalidated
    }

    pub fn expires_at_ms(&self) -> Option<i64> {
        self.lock().expires_at_ms
    }

    pub fn set_expiry(&self, expiry: i64) {
        let mut facts = self.lock();
        if !facts.invalidated {
            facts.expires_at_ms = Some(expiry);
        }
    }

    /// Share one bounded check even if the original caller stops waiting.
    /// Its answer belongs only to this generation of this login.
    pub async fn check(
        self: &Arc<Self>,
        read: impl Future<Output = Result<(bool, Option<i64>), Value>> + Send + 'static,
    ) -> Option<Result<bool, Value>> {
        let mut answer = {
            let mut facts = self.lock();
            if facts.invalidated {
                return None;
            }
            facts
                .asking
                .get_or_insert_with(|| {
                    let (send, recv) = watch::channel(None);
                    let login = Arc::clone(self);
                    tokio::spawn(async move {
                        let result = read.await;
                        let mut facts = login.lock();
                        if !facts.invalidated
                            && let Ok((true, expiry)) = &result
                        {
                            facts.expires_at_ms = *expiry;
                        }
                        facts.asking = None;
                        send.send_replace(Some(result.map(|(confirmed, _)| confirmed)));
                    });
                    recv
                })
                .clone()
        };
        let result = answer.wait_for(Option::is_some).await.ok()?.clone()?;
        if result.is_ok() && self.invalidated() {
            None
        } else {
            Some(result)
        }
    }

    /// A list can outlive sign-in evidence. Serve the last successful answer
    /// while one background refresh runs, even if that refresh fails.
    pub fn models(
        self: &Arc<Self>,
        now: i64,
        allow_hint: bool,
        read: impl Future<Output = Option<Value>> + Send + 'static,
    ) -> Option<ModelList> {
        let mut facts = self.lock();
        if facts.invalidated {
            return None;
        }
        facts.expire_models(now);
        if let Some((at, models)) = &facts.models
            && !facts.hint_only
            && recent(*at, now)
        {
            return Some(ModelList::Current(models.clone()));
        }
        if facts.listing.is_none() {
            let (finished, waiting) = watch::channel(());
            facts.listing = Some(waiting);
            let login = Arc::clone(self);
            tokio::spawn(async move {
                let answer = read.await;
                let mut facts = login.lock();
                facts.listing = None;
                if !facts.invalidated
                    && let Some(models) = answer
                {
                    facts.models = Some((now, models));
                    facts.hint_only = false;
                }
                drop(finished);
            });
        }
        facts
            .models
            .as_ref()
            .filter(|(at, _)| {
                *at <= now && self.identity.identified() && (!facts.hint_only || allow_hint)
            })
            .map(|(_, models)| ModelList::Refreshing(models.clone()))
    }

    /// A cold lookup can spend the rest of its budget waiting for the
    /// existing reader. This never starts a listing or accepts an old hint.
    pub async fn current_models(&self, now: i64) -> Option<ModelList> {
        let waiting = self.lock().listing.clone();
        if let Some(mut waiting) = waiting {
            let _ = waiting.changed().await;
        }
        let facts = self.lock();
        let (at, models) = facts.models.as_ref()?;
        (!facts.invalidated && !facts.hint_only && recent(*at, now))
            .then(|| ModelList::Current(models.clone()))
    }

    pub fn confirmed(&self, now: i64) -> bool {
        let facts = self.lock();
        !facts.invalidated
            && facts.expires_at_ms.is_none_or(|at| at > now)
            && facts.confirmed.is_some_and(|at| self.accepts(at, now))
    }
}

#[derive(Default)]
pub struct Memory(Mutex<Vec<Arc<Login>>>);

impl Memory {
    pub fn bind(&self, identity: Identity, now: i64) -> Arc<Login> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|entry| {
            let mut facts = entry.lock();
            facts.expire_models(now);
            let expired = facts.touched <= now
                && !recent(facts.touched, now)
                && (facts.models.is_none() || !entry.identity.identified())
                && facts.listing.is_none()
                && facts.asking.is_none();
            drop(facts);
            if expired {
                entry.invalidate();
            }
            !expired
        });
        let mut after = None;
        let mut models = None;
        if let Some(index) = entries.iter().position(|old| {
            old.identity.provider == identity.provider
                && old.identity.profile.reference_id() == identity.profile.reference_id()
        }) {
            let old = &entries[index];
            if old.identity == identity && !old.lock().invalidated {
                old.lock().touched = now;
                return Arc::clone(old);
            }
            let previous = old.invalidate();
            if identity.renewed_from(&old.identity) {
                models = previous.models;
            }
            after = Some(now);
            entries.swap_remove(index);
        }
        let hint_only =
            models.is_some() && matches!(identity.model_owner, Some(ModelOwner::ManagedFiles(_)));
        let entry = Arc::new(Login {
            identity,
            after,
            facts: Mutex::new(Facts {
                models,
                hint_only,
                touched: now,
                ..Default::default()
            }),
        });
        entries.push(Arc::clone(&entry));
        entry
    }

    pub fn revoke(&self, provider: &ProviderIdV1, profile: &AgentExecutionProfileV1, now: i64) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut found = false;
        for entry in entries
            .iter_mut()
            .filter(|e| e.identity.matches(provider, profile))
        {
            found = true;
            // An older report cannot revoke a newer sign-in.
            if entry.identity.written > Some(now)
                || entry.lock().confirmed > Some(now)
                || entry.after > Some(now)
            {
                continue;
            }
            entry.invalidate();
            *entry = Arc::new(Login {
                identity: entry.identity.clone(),
                after: Some(now),
                facts: Mutex::new(Facts {
                    touched: now,
                    ..Default::default()
                }),
            });
        }

        if !found {
            // Even a sign-out before the first question supersedes usage
            // still on disk. Keep no name or credential in the tombstone.
            entries.push(Arc::new(Login {
                identity: Identity {
                    provider: provider.clone(),
                    profile: profile.clone(),
                    account: None,
                    model_owner: None,
                    paid: false,
                    written: None,
                },
                after: Some(now),
                facts: Mutex::new(Facts {
                    touched: now,
                    ..Default::default()
                }),
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::oneshot;

    fn identity(generation: &str) -> Identity {
        Identity {
            provider: ProviderIdV1::new("antigravity").unwrap(),
            profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "east".into(),
                credential_generation: Some(generation.into()),
            },
            account: None,
            model_owner: Some(ModelOwner::ManagedFiles(vec!["one".into(), "two".into()])),
            paid: false,
            written: Some(5),
        }
    }

    #[test]
    fn provider_suggestion_evidence_does_not_move_across_a_generation_or_renew_on_read() {
        let memory = Memory::default();
        let one = memory.bind(identity("first"), 10);
        one.confirm(10, 10);
        assert!(one.confirmed(TEN_MINUTES + 9));
        assert!(!one.confirmed(TEN_MINUTES + 10));
        assert!(!one.confirmed(9));
        let two = memory.bind(identity("second"), 30);
        two.confirm(10, 30);
        one.confirm(31, 31);
        assert!(!two.confirmed(31));
        assert!(!one.confirmed(31));
        two.confirm(32, 32);
        assert!(two.confirmed(33));
        let mut changed = identity("second");
        changed.written = Some(34);
        let login = memory.bind(changed, 35);
        assert!(!login.confirmed(35));
    }

    async fn with_models(memory: &Memory, id: Identity) -> Arc<Login> {
        let login = memory.bind(id, 10);
        login.confirm(10, 10);
        assert!(
            login
                .models(10, false, async { Some(json!(["gemini"])) })
                .is_none()
        );
        tokio::task::yield_now().await;
        assert!(login.lock().models.is_some());
        login
    }

    #[tokio::test]
    async fn first_lookup_after_eleven_minutes_keeps_models_but_rechecks_sign_in() {
        let memory = Memory::default();
        let id = identity("first");
        with_models(&memory, id.clone()).await;
        let now = 10 + 11 * 60 * 1000;
        let login = memory.bind(id, now);
        assert!(!login.confirmed(now));
        login.confirm(now, now);
        assert!(login.confirmed(now));
        assert_eq!(
            login.models(now, false, async { None }),
            Some(ModelList::Refreshing(json!(["gemini"])))
        );
    }

    #[tokio::test]
    async fn renewal_keeps_only_the_completed_list_for_the_same_managed_login() {
        let memory = Memory::default();
        let mut id = identity("first");
        let previous = with_models(&memory, id.clone()).await;
        previous.set_expiry(500);
        id.written = Some(20);
        let renewed = memory.bind(id, 25);
        assert!(previous.invalidated());
        assert!(!renewed.confirmed(25));
        assert_eq!(renewed.expires_at_ms(), None);
        assert!(renewed.models(25, false, std::future::pending()).is_none());
        assert_eq!(
            renewed.models(25, true, async { None }),
            Some(ModelList::Refreshing(json!(["gemini"])))
        );
    }

    #[tokio::test]
    async fn a_changed_file_set_or_generation_cannot_take_a_model_hint_or_a_late_refresh() {
        let original = identity("first");
        let mut changed_files = original.clone();
        changed_files.model_owner =
            Some(ModelOwner::ManagedFiles(vec!["one".into(), "three".into()]));
        for (original, mut replacement) in [
            (original.clone(), changed_files),
            (original, identity("second")),
            (identity(""), identity("")),
        ] {
            let memory = Memory::default();
            let previous = with_models(&memory, original).await;
            let (finish, wait) = oneshot::channel();
            let now = TEN_MINUTES + 20;
            let refresh = async move {
                wait.await.unwrap();
                Some(json!(["late"]))
            };
            assert!(previous.models(now, true, refresh).is_some());
            replacement.written = Some(now);
            let next = memory.bind(replacement, now + 1);
            finish.send(()).unwrap();
            tokio::task::yield_now().await;
            assert!(previous.invalidated());
            assert!(previous.lock().models.is_none());
            assert!(!next.confirmed(now + 1));
            assert!(next.models(now + 1, true, std::future::pending()).is_none());
        }
    }

    #[tokio::test]
    async fn a_renewal_requires_the_same_account_and_organization_for_named_choices() {
        let mut original = identity("first");
        original.provider = ProviderIdV1::new("codex").unwrap();
        original.account = Some("workspace".into());
        original.model_owner = Some(ModelOwner::AccountGroup("workspace-user".into()));
        for pair in [Some("workspace-user"), Some("workspace-other"), None] {
            let memory = Memory::default();
            with_models(&memory, original.clone()).await;
            let mut next = original.clone();
            next.model_owner = pair.map(|pair| ModelOwner::AccountGroup(pair.into()));
            next.written = Some(20);
            let login = memory.bind(next, 25);
            assert!(!login.confirmed(25));
            assert_eq!(
                login.models(25, false, std::future::pending()).is_some(),
                pair == Some("workspace-user")
            );
        }
    }

    #[tokio::test]
    async fn signing_out_before_renewal_removes_even_the_model_hint() {
        let memory = Memory::default();
        let mut id = identity("first");
        with_models(&memory, id.clone()).await;
        memory.revoke(&id.provider, &id.profile, 15);
        id.written = Some(20);
        let login = memory.bind(id, 25);
        assert!(!login.confirmed(25));
        assert!(login.models(25, true, std::future::pending()).is_none());
    }

    #[tokio::test]
    async fn reads_and_failed_refreshes_cannot_keep_a_list_or_an_idle_entry_forever() {
        let memory = Memory::default();
        let id = identity("first");
        let login = with_models(&memory, id.clone()).await;
        let expires = 10 + MODEL_LIST_LIFETIME;
        let active = memory.bind(id.clone(), expires - 1);
        assert!(active.models(expires - 1, false, async { None }).is_some());
        tokio::task::yield_now().await;
        assert!(active.models(expires, false, async { None }).is_none());
        tokio::task::yield_now().await;
        assert!(
            memory
                .bind(id, expires + TEN_MINUTES)
                .lock()
                .models
                .is_none()
        );
        assert!(login.invalidated());
    }

    #[tokio::test]
    async fn a_failed_refresh_does_not_date_the_list_or_confirm_the_login() {
        let memory = Memory::default();
        let login = with_models(&memory, identity("first")).await;
        let now = TEN_MINUTES + 10;
        let original = Some(ModelList::Refreshing(json!(["gemini"])));
        assert_eq!(login.models(now, false, async { None }), original);
        tokio::task::yield_now().await;
        assert_eq!(
            login.models(now + 1, false, async { Some(json!(["new"])) }),
            original
        );
        assert_eq!(
            login.models(now + 1, false, async { panic!("duplicate") }),
            original
        );
        tokio::task::yield_now().await;
        assert_eq!(
            login.models(now + 2, false, std::future::pending()),
            Some(ModelList::Current(json!(["new"])))
        );
        assert!(!login.confirmed(now + 2));
    }

    #[tokio::test]
    async fn provider_suggestion_coalesces_background_models_and_drops_a_late_list_after_sign_out()
    {
        let memory = Memory::default();
        let id = identity("first");
        let login = memory.bind(id.clone(), 10);
        let listing = json!({"models":[{"value":"gemini-4-neon"}]});
        let (finish, wait) = oneshot::channel();
        let slow = async move {
            wait.await.unwrap();
            Some(json!({"models":[]}))
        };
        assert!(login.models(10, false, slow).is_none());
        assert!(
            login
                .models(10, false, async { panic!("duplicate list") })
                .is_none()
        );
        tokio::task::yield_now().await;
        memory.revoke(&id.provider, &id.profile, 11);
        let next = memory.bind(id, 12);
        let expected = listing.clone();
        assert!(
            next.models(12, false, async move { Some(expected) })
                .is_none()
        );
        finish.send(()).unwrap();
        tokio::task::yield_now().await;
        assert!(login.lock().models.is_none());
        assert_eq!(
            next.models(4000, false, async { panic!("warm lookup") }),
            Some(ModelList::Current(listing))
        );
        assert!(!next.confirmed(4000));
    }

    #[tokio::test]
    async fn a_shared_check_cannot_restore_an_expiry_after_sign_out() {
        let memory = Memory::default();
        let id = identity("first");
        let login = memory.bind(id.clone(), 10);
        let (finish, wait) = oneshot::channel();
        let check = login.check(async move {
            wait.await.unwrap();
            Ok((true, Some(5000)))
        });
        let duplicate = login.check(async { panic!("duplicate check") });
        let sign_out = async {
            memory.revoke(&id.provider, &id.profile, 11);
            finish.send(()).unwrap();
        };
        let (first, second, ()) = tokio::join!(biased; check, duplicate, sign_out);
        assert!(first.is_none() && second.is_none());
        assert_eq!(login.expires_at_ms(), None);
        assert!(!memory.bind(id, 12).confirmed(12));
    }
}
