//! A bounded read on the host that holds the login. Shared session
//! directories carry no account identity: only Dure's bindings can supply it.
use crate::{BackendDispatchError, ServiceState};
use dure_app::ProviderCredentialProfileStore;
use dure_app::ProviderIdV1;
use dure_app_sqlite::UsageBinding;
use dure_provider_profile::usage_scan::{Call, CallCache, Scan};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

pub(crate) const OPERATION: &str = "account_usage.by_agent";
const MAX_BINDINGS: usize = 32768;
const MAX_ROWS: usize = 2000;
const INVALID: &str = "provider_recovery_request_invalid";
const FAILED: &str = "account_usage_read_failed";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    provider_id: Option<ProviderIdV1>,
    account_id: Option<String>,
    hours: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    provider_id: &'static str,
    account_id: Option<String>,
    agent_id: Option<String>,
    agent_name: Option<String>,
    calls: u64,
    input: u64,
    cached: u64,
    cache_write: Option<u64>,
    output: u64,
    first_at_ms: i64,
    last_at_ms: i64,
    uncertain: bool,
}

#[derive(Default)]
struct History {
    by_conversation: HashMap<String, Vec<UsageBinding>>,
    aliases: HashMap<String, String>,
}

impl History {
    fn at(&self, call: &Call) -> (Option<&UsageBinding>, bool) {
        let Some(points) = self.by_conversation.get(&call.conversation) else {
            return (None, true);
        };
        let end = points.partition_point(|p| p.at <= call.at);
        // No receipt survived for a call before the first known selection.
        // Show the earliest possible login with '?' instead of claiming it.
        let index = end.saturating_sub(1);
        let point = &points[index];
        let ambiguous = index > 0 && points[index - 1].at == point.at;
        (Some(point), end == 0 || ambiguous || call.uncertain)
    }
}

fn safe_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(char::is_control)
}

pub(crate) fn agent_name<'a>(id: &'a str, name: &'a str) -> &'a str {
    if safe_name(name) { name } else { id }
}

// One timer per active cache. It holds no service or cache alive and a
// request only moves its deadline. Expire even if nobody asks again.
#[derive(Default)]
pub(super) struct CachedCalls {
    reader: CallCache,
    expires: Option<Instant>,
}

impl CachedCalls {
    async fn acquire(calls: &Arc<Mutex<Self>>) -> OwnedMutexGuard<Self> {
        let mut guard = Arc::clone(calls).lock_owned().await;
        let mut deadline = Instant::now() + Duration::from_secs(600);
        if guard.expires.replace(deadline).is_none() {
            let weak = Arc::downgrade(calls);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep_until(deadline).await;
                    let Some(cache) = weak.upgrade() else { return };
                    let mut current = cache.lock().await;
                    if let Some(next) = current.expires
                        && next > Instant::now()
                    {
                        deadline = next;
                        continue;
                    }
                    let expired = std::mem::take(&mut *current);
                    tokio::task::spawn_blocking(move || drop(expired));
                    return;
                }
            });
        }
        guard
    }
}

fn report(
    scan: Scan,
    histories: BTreeMap<&str, History>,
    account: Option<&str>,
    from: i64,
    to: i64,
) -> Value {
    let mut rows = BTreeMap::new();
    let mut unknown_account_calls = 0_u64;
    let mut complete = scan.complete;
    for call in &scan.calls {
        let history = &histories[call.provider];
        let (binding, uncertain) = history.at(call);
        let login = binding
            .map(|b| {
                history
                    .aliases
                    .get(&b.account)
                    .unwrap_or(&b.account)
                    .as_str()
            })
            .or(call.account.as_deref());
        if account.is_some() && account != login {
            if login.is_none() {
                unknown_account_calls += 1;
            }
            continue;
        }
        let key = (call.provider, login, binding.map(|b| b.agent_id.as_str()));
        if rows.len() == MAX_ROWS && !rows.contains_key(&key) {
            complete = false;
            continue;
        }
        let row = rows.entry(key).or_insert_with(|| Row {
            provider_id: call.provider,
            account_id: login.map(String::from),
            agent_id: binding.map(|b| b.agent_id.clone()),
            agent_name: binding.map(|b| agent_name(&b.agent_id, &b.name).to_owned()),
            calls: 0,
            input: 0,
            cached: 0,
            cache_write: call.cache_write.map(|_| 0),
            output: 0,
            first_at_ms: call.at,
            last_at_ms: call.at,
            uncertain: false,
        });
        row.calls += 1;
        row.input = row.input.saturating_add(call.input);
        row.cached = row.cached.saturating_add(call.cached);
        row.output = row.output.saturating_add(call.output);
        if let Some(writes) = &mut row.cache_write {
            *writes = writes.saturating_add(call.cache_write.unwrap_or_default());
        }
        row.first_at_ms = row.first_at_ms.min(call.at);
        row.last_at_ms = row.last_at_ms.max(call.at);
        row.uncertain |= uncertain;
    }
    let mut answer = json!({
        "schemaVersion":1, "fromMs":from, "toMs":to, "complete":complete,
        "resumable":scan.resumable, "rows":rows.into_values().collect::<Vec<_>>()
    });
    if account.is_some() {
        answer["unknownAccountCalls"] = json!(unknown_account_calls);
    }
    answer
}

pub(crate) async fn read(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: Request = serde_json::from_value(body.clone()).map_err(|_| INVALID)?;
    let provider = request.provider_id.as_ref().map(ProviderIdV1::as_str);
    let account = request.account_id.as_deref();
    if request.schema_version != 1
        || !matches!(provider, None | Some("codex" | "claude"))
        || !(1..=720).contains(&request.hours)
        || account.is_some_and(|id| dure_app_protocol::validate_domain_id(id).is_err())
    {
        return Err(INVALID.into());
    }
    let to = crate::now_ms().map_err(|_| FAILED)?;
    let from = to - i64::from(request.hours) * 3_600_000;
    let deadline = Instant::now() + Duration::from_secs(4);
    tokio::time::timeout_at(deadline, collect(state, request, from, to, deadline))
        .await
        .unwrap_or_else(|_| {
            Ok(json!({
                "schemaVersion":1,"fromMs":from,"toMs":to,"complete":false,"resumable":true,"rows":[]
            }))
        })
}

async fn collect(
    state: &ServiceState,
    request: Request,
    from: i64,
    to: i64,
    deadline: Instant,
) -> Result<Value, BackendDispatchError> {
    let provider = request.provider_id.as_ref().map(ProviderIdV1::as_str);
    let account = request.account_id.as_deref();
    let mut histories = BTreeMap::new();
    let mut folders = Vec::new();
    let mut known = account.is_none() || account == Some("default");
    let mut complete = true;
    for name in ["claude", "codex"] {
        if provider.is_some_and(|p| p != name) {
            continue;
        }
        let id = ProviderIdV1::new(name).map_err(|_| INVALID)?;
        let mut history = History::default();
        let mut profiles = state
            .store
            .provider_credential_profiles(&id)
            .await
            .map_err(|_| FAILED)?;
        profiles.sort_by_key(|p| {
            (
                Some(p.reference_id.as_str()) != account,
                p.reference_id.clone(),
            )
        });
        let mut logins = HashMap::new();
        let bounded = profiles.len() <= super::MAX_PROFILES;
        for profile in profiles {
            known |= Some(profile.reference_id.as_str()) == account;
            let canonical = logins
                .entry(profile.credential_generation)
                .or_insert_with(|| profile.reference_id.clone());
            history
                .aliases
                .insert(profile.reference_id, canonical.clone());
        }
        if bounded {
            for (account_id, folder) in state
                .credential_profiles
                .registered_folders(&id)
                .await
                .map_err(|_| FAILED)?
            {
                if let Some(folder) = folder
                    && history.aliases.get(&account_id) == Some(&account_id)
                {
                    folders.push((name, account_id, folder));
                }
            }
        } else {
            complete = false;
        }
        let mut points = state
            .store
            .usage_bindings(&id, MAX_BINDINGS as i64 + 1)
            .await
            .map_err(|_| FAILED)?;
        if points.len() > MAX_BINDINGS {
            complete = false;
            points.truncate(MAX_BINDINGS);
        }
        for point in points {
            known |= Some(point.account.as_str()) == account;
            history
                .by_conversation
                .entry(point.conversation.clone())
                .or_default()
                .push(point);
        }
        for points in history.by_conversation.values_mut() {
            points.sort_by(|a, b| {
                (a.at, &a.agent_id, &a.account).cmp(&(b.at, &b.agent_id, &b.account))
            });
            points.dedup_by(|a, b| {
                a.agent_id == b.agent_id && a.at == b.at && a.account == b.account
            });
        }
        histories.insert(name, history);
    }
    if !known && complete {
        return Err("provider_account_not_found".into());
    }
    let home = state.account_usage.person_home.clone();
    // Wait inside the request deadline without occupying a blocking worker.
    let mut cache = CachedCalls::acquire(&state.account_usage.calls).await;
    tokio::task::spawn_blocking(move || {
        let mut scan = match home {
            Some(home) => cache.reader.scan_bound(
                &home,
                request.provider_id.as_ref().map(ProviderIdV1::as_str),
                from..=to,
                &folders,
                // Leave room to aggregate the snapshot before the request expires.
                deadline.into_std() - Duration::from_millis(300),
                &|conversation, at| {
                    histories
                        .get("claude")
                        .and_then(|h| h.by_conversation.get(conversation))
                        .and_then(|points| points.first())
                        .is_some_and(|p| p.at <= at)
                },
            ),
            None => Scan {
                calls: vec![],
                bytes: 0,
                complete: false,
                resumable: false,
            },
        };
        drop(cache);
        scan.complete &= complete;
        report(scan, histories, request.account_id.as_deref(), from, to)
    })
    .await
    .map_err(|_| FAILED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn usage_cache_expires_only_after_ten_idle_minutes() {
        let calls = Arc::default();
        drop(CachedCalls::acquire(&calls).await);
        tokio::time::advance(Duration::from_secs(540)).await;
        drop(CachedCalls::acquire(&calls).await);
        tokio::time::advance(Duration::from_secs(599)).await;
        tokio::task::yield_now().await;
        assert!(calls.lock().await.expires.is_some());
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(calls.lock().await.expires.is_none());
    }

    #[test]
    fn usage_names_allow_slashes_but_reject_control_characters() {
        assert_eq!(agent_name("a1", "bad\n"), "a1");
        assert_eq!(agent_name("a2", "  "), "a2");
        assert!(safe_name("서울/QA\\Lead"));
        assert!(!safe_name("line\nbreak"));
    }

    #[test]
    fn unknown_agents_stay_on_their_own_login_and_an_early_call_is_uncertain() {
        let mut history = History::default();
        history.by_conversation.insert(
            "chat".into(),
            vec![UsageBinding {
                agent_id: "worker".into(),
                name: "Review".into(),
                conversation: "chat".into(),
                account: "work".into(),
                at: 5,
            }],
        );
        let call = |session: &str, account: &str| Call {
            provider: "claude",
            conversation: session.into(),
            account: Some(account.into()),
            at: 1,
            input: 7,
            cached: 4,
            cache_write: Some(2),
            output: 8,
            uncertain: false,
        };
        let scan = Scan {
            calls: vec![
                call("other", "home"),
                call("another", "home"),
                call("other", "work"),
                call("chat", "work"),
            ],
            bytes: 0,
            complete: true,
            resumable: false,
        };
        let answer = report(scan, BTreeMap::from([("claude", history)]), None, 0, 10);
        let rows = answer["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["calls"], 2);
        assert_eq!(rows[0]["accountId"], "home");
        assert_eq!(rows[0]["cacheWrite"], 4);
        assert!(rows[0]["agentId"].is_null());
        assert_eq!(rows[1]["accountId"], "work");
        assert!(rows[1]["agentName"].is_null());
        assert_eq!(rows[2]["agentName"], "Review");
        assert!(rows.iter().all(|row| row["uncertain"] == true));
    }
}
