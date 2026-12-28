//! Memory belongs to one execution host. No prompt, launch plan, credential,
//! or usage value is kept here. A catalog by itself proves no sign-in.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dure_app::{AgentExecutionProfileV1, ProviderIdV1};
use serde_json::Value;
use tokio::sync::watch;

const TEN_MINUTES: i64 = 10 * 60 * 1000;

fn recent(at: i64, now: i64) -> bool {
    (0..TEN_MINUTES).contains(&now.saturating_sub(at))
}

#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    pub provider: ProviderIdV1,
    pub profile: AgentExecutionProfileV1,
    pub account: Option<String>,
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
    listing: bool,
    asking: Option<Answer>,
    invalidated: bool,
    touched: i64,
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
    fn invalidate(&self) {
        *self.lock() = Facts {
            invalidated: true,
            ..Facts::default()
        };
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

    /// One refresh for overlapping misses. Nobody waits for the listing.
    pub fn models(
        self: &Arc<Self>,
        now: i64,
        read: impl Future<Output = Option<Value>> + Send + 'static,
    ) -> Option<Value> {
        let mut facts = self.lock();
        if facts.invalidated {
            return None;
        }
        if let Some((at, models)) = &facts.models
            && recent(*at, now)
        {
            return Some(models.clone());
        }
        if !facts.listing {
            facts.listing = true;
            let login = Arc::clone(self);
            tokio::spawn(async move {
                let answer = read.await;
                let mut facts = login.lock();
                facts.listing = false;
                if !facts.invalidated
                    && let Some(models) = answer
                {
                    facts.models = Some((now, models));
                }
            });
        }
        None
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
            let facts = entry.lock();
            let expired = facts.touched <= now
                && !recent(facts.touched, now)
                && !facts.listing
                && facts.asking.is_none();
            drop(facts);
            if expired {
                entry.invalidate();
            }
            !expired
        });
        let mut after = None;
        if let Some(index) = entries.iter().position(|old| {
            old.identity.provider == identity.provider
                && old.identity.profile.reference_id() == identity.profile.reference_id()
        }) {
            let old = &entries[index];
            if old.identity == identity && !old.lock().invalidated {
                old.lock().touched = now;
                return Arc::clone(old);
            }
            old.invalidate();
            after = Some(now);
            entries.swap_remove(index);
        }
        let entry = Arc::new(Login {
            identity,
            after,
            facts: Mutex::new(Facts {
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
        assert!(login.models(10, slow).is_none());
        assert!(
            login
                .models(10, async { panic!("duplicate list") })
                .is_none()
        );
        tokio::task::yield_now().await;
        memory.revoke(&id.provider, &id.profile, 11);
        let next = memory.bind(id, 12);
        let expected = listing.clone();
        assert!(next.models(12, async move { Some(expected) }).is_none());
        finish.send(()).unwrap();
        tokio::task::yield_now().await;
        assert!(login.lock().models.is_none());
        assert_eq!(
            next.models(4000, async { panic!("warm lookup") }),
            Some(listing)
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
