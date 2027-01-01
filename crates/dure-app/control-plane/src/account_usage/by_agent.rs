//! A bounded read on the host that holds the login. Shared session
//! directories carry no account identity: only Dure's bindings can supply it.
mod combined;
#[cfg(test)]
#[path = "by_agent/compaction_tests.rs"]
mod compaction_tests;
mod compactions;

use crate::{BackendDispatchError, ServiceState};
use dure_app::ProviderCredentialProfileStore;
use dure_app::ProviderIdV1;
use dure_app_sqlite::UsageBinding;
use dure_provider_profile::usage_scan::{Call, CallCache, Origin, Scan};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

pub(crate) const OPERATION: &str = "account_usage.by_agent";
const COMPARE: &str = "account_usage.by_agent.compare.v1";
const MODELS: &str = "account_usage.by_agent.models.v1";
const MAX_BINDINGS: usize = 32768;
// Two windows share one answer, which may have 2 MiB.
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
    compare: Option<bool>,
    #[serde(skip)]
    models: bool,
}

impl Request {
    fn parse(body: &Value, capabilities: &[String]) -> Result<Self, BackendDispatchError> {
        let mut request: Self = serde_json::from_value(body.clone()).map_err(|_| INVALID)?;
        let extended = capabilities.iter().any(|cap| cap == COMPARE);
        if body.get("compare").is_some() && (!extended || request.compare.is_none()) {
            return Err(INVALID.into());
        }
        // None preserves the original response for a client that knows
        // only v1. A capable client gets the split even without --compare.
        if extended {
            request.compare.get_or_insert(false);
        }
        request.models = extended
            && request.account_id.is_none()
            && capabilities.iter().any(|cap| cap == MODELS);
        Ok(request)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    provider_id: &'static str,
    account_id: Option<String>,
    agent_id: Option<String>,
    agent_name: Option<String>,
    #[serde(flatten)]
    total: Totals,
    #[serde(skip_serializing_if = "Option::is_none")]
    breakdown: Option<Breakdown>,
    first_at_ms: i64,
    last_at_ms: i64,
    uncertain: bool,
}

#[derive(Serialize, Default, Clone, Copy)]
#[serde(rename_all = "camelCase")]
struct Totals {
    calls: u64,
    input: u64,
    cached: u64,
    cache_write: Option<u64>,
    output: u64,
}

impl Totals {
    fn empty(call: &Call) -> Self {
        Self {
            cache_write: call.cache_write.map(|_| 0),
            ..Self::default()
        }
    }

    fn tokens(&self) -> u64 {
        self.input
            .saturating_add(self.cached)
            .saturating_add(self.cache_write.unwrap_or_default())
            .saturating_add(self.output)
    }

    fn add(&mut self, call: &Call) {
        self.calls += 1;
        self.input = self.input.saturating_add(call.input);
        self.cached = self.cached.saturating_add(call.cached);
        self.output = self.output.saturating_add(call.output);
        if let Some(writes) = &mut self.cache_write {
            *writes = writes.saturating_add(call.cache_write.unwrap_or_default());
        }
    }
}

#[derive(Serialize)]
struct Breakdown {
    itself: Totals,
    forks: Totals,
    unknown: Totals,
}

impl Breakdown {
    fn empty(total: Totals) -> Self {
        Self {
            itself: total,
            forks: total,
            unknown: total,
        }
    }

    fn add(&mut self, call: &Call) {
        match call.origin {
            Origin::Itself => &mut self.itself,
            Origin::Fork => &mut self.forks,
            Origin::Unknown => &mut self.unknown,
        }
        .add(call);
    }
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
    compare: Option<bool>,
    models: bool,
) -> Value {
    let limit = if compare == Some(true) {
        MAX_ROWS / 2
    } else {
        MAX_ROWS
    };
    let window = |from, to| {
        window(
            &scan,
            &histories,
            account,
            (from, to),
            limit,
            compare.is_some(),
            models,
        )
    };
    let mut current = window(from, to);
    current["schemaVersion"] = json!(1);
    if compare == Some(true) {
        current["previous"] = window(from - (to - from), from - 1);
    }
    current
}

fn window(
    scan: &Scan,
    histories: &BTreeMap<&str, History>,
    account: Option<&str>,
    (from, to): (i64, i64),
    limit: usize,
    split: bool,
    models: bool,
) -> Value {
    let mut combined = models.then(combined::Combined::default);
    let mut rows = BTreeMap::new();
    let mut unknown_account_calls = 0_u64;
    let mut complete = scan.complete || scan.complete_after_ms.is_some_and(|last| last < from);
    let resumable = !complete && scan.resumable;
    for call in scan
        .calls
        .iter()
        .filter(|call| (from..=to).contains(&call.at))
    {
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
        let logins = rows.len() + usize::from(!rows.contains_key(&key));
        if logins > limit
            || combined
                .as_mut()
                .is_some_and(|view| !view.record(call, binding, login, uncertain, limit - logins))
        {
            complete = false;
            continue;
        }
        let row = rows.entry(key).or_insert_with(|| {
            let empty = Totals::empty(call);
            Row {
                provider_id: call.provider,
                account_id: login.map(String::from),
                agent_id: binding.map(|b| b.agent_id.clone()),
                agent_name: binding.map(|b| agent_name(&b.agent_id, &b.name).to_owned()),
                total: empty,
                breakdown: split.then(|| Breakdown::empty(empty)),
                first_at_ms: call.at,
                last_at_ms: call.at,
                uncertain: false,
            }
        });
        row.total.add(call);
        if let Some(parts) = &mut row.breakdown {
            parts.add(call);
        }
        row.first_at_ms = row.first_at_ms.min(call.at);
        row.last_at_ms = row.last_at_ms.max(call.at);
        row.uncertain |= uncertain;
    }
    let mut answer = json!({
        "fromMs":from, "toMs":to, "complete":complete,
        "resumable":resumable, "rows":rows.into_values().collect::<Vec<_>>()
    });
    if let Some(combined) = combined {
        // Partial scans can omit the intervening call or boundary.
        let details = if complete {
            compactions::measure(scan, histories, from..=to)
        } else {
            BTreeMap::new()
        };
        answer["agents"] = combined.finish(details);
    }
    if account.is_some() {
        answer["unknownAccountCalls"] = json!(unknown_account_calls);
    }
    answer
}

pub(crate) async fn read(
    state: &ServiceState,
    transport: &crate::BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let request = Request::parse(&transport.body, &transport.expected.required_capabilities)?;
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
    let compare = request.compare;
    let models = request.models;
    let deadline = Instant::now() + Duration::from_secs(4);
    tokio::time::timeout_at(deadline, collect(state, request, from, to, deadline))
        .await
        .unwrap_or_else(|_| {
            Ok(report(
                Scan {
                    resumable: true,
                    ..Scan::default()
                },
                BTreeMap::new(),
                None,
                from,
                to,
                compare,
                models,
            ))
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
        let start = if request.compare == Some(true) {
            from - (to - from)
        } else {
            from
        };
        let mut scan = match home {
            Some(home) => cache.reader.scan_bound(
                &home,
                request.provider_id.as_ref().map(ProviderIdV1::as_str),
                start..=to,
                &folders,
                // Leave room to aggregate the snapshot before the request expires.
                deadline.into_std() - Duration::from_millis(300),
                &|provider, conversation| {
                    if provider == "codex" && request.compare.is_none() {
                        return None;
                    }
                    histories
                        .get(provider)?
                        .by_conversation
                        .get(conversation)?
                        .first()
                        .map(|p| p.at)
                },
            ),
            None => Scan::default(),
        };
        drop(cache);
        if !complete {
            scan.complete = false;
            scan.complete_after_ms = None;
        }
        report(
            scan,
            histories,
            request.account_id.as_deref(),
            from,
            to,
            request.compare,
            request.models,
        )
    })
    .await
    .map_err(|_| FAILED.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_workers_keep_their_calls_and_each_window_balances() {
        use std::fs;
        let home = tempfile::tempdir().unwrap();
        let write = |path: &str, records: Vec<Value>| {
            let path = home.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                records
                    .into_iter()
                    .map(|v| format!("{v}\n"))
                    .collect::<String>(),
            )
            .unwrap();
        };
        let stamp = "2026-01-01T00:00:02Z";
        let from = 1_767_225_602_000;
        let claude = |session, id, side| {
            json!({"timestamp":stamp,"sessionId":session,
            "isSidechain":side,"message":{"id":id,"content":"private","usage":{"input_tokens":7,
            "cache_read_input_tokens":3,"cache_creation_input_tokens":4,"output_tokens":2}}})
        };
        let mut old = claude("lead-session", "old", json!(false));
        old["timestamp"] = json!("2026-01-01T00:00:01.999Z");
        write(
            ".claude/projects/main.jsonl",
            vec![
                old,
                claude("lead-session", "one", json!(false)),
                claude("lead-session", "missing", Value::Null),
                claude("worker-session", "fresh", json!(false)),
            ],
        );
        write(
            ".claude/projects/sub.jsonl",
            vec![
                claude("lead-session", "one", json!(true)),
                claude("lead-session", "two", json!(true)),
                claude("lead-session", "three", json!(true)),
            ],
        );
        let header = |payload: Value| json!({"type":"session_meta","payload":payload});
        let token = |n| {
            json!({"timestamp":stamp,"type":"event_msg","payload":{"type":"token_count",
            "info":{"total_token_usage":{"input_tokens":10*n,"cached_input_tokens":3*n,"output_tokens":2*n}}}})
        };
        write(
            ".codex/sessions/main.jsonl",
            vec![
                header(json!({"id":"lead-session","session_id":"lead-session"})),
                token(1),
            ],
        );
        write(
            ".codex/sessions/fork.jsonl",
            vec![
                header(json!({"id":"child","forked_from_id":"lead-session"})),
                token(1),
                token(2),
                token(3),
            ],
        );
        write(
            ".codex/sessions/worker.jsonl",
            vec![
                header(json!({"id":"worker-session","session_id":"lead-session",
            "source":{"subagent":{"thread_spawn":{"parent_thread_id":"lead-session"}}}})),
                token(1),
            ],
        );
        write(
            ".codex/sessions/unknown.jsonl",
            vec![
                header(json!({"session_id":"lead-session"})),
                json!({"timestamp":"2026-01-01T00:00:03Z","payload":{"type":"token_count","info":{
                "last_token_usage":{"input_tokens":10,"cached_input_tokens":3,"output_tokens":2}}}}),
            ],
        );
        let mut histories = BTreeMap::new();
        for provider in ["claude", "codex"] {
            let mut history = History::default();
            for agent in ["lead", "worker"] {
                let conversation = format!("{agent}-session");
                history.by_conversation.insert(
                    conversation.clone(),
                    vec![UsageBinding {
                        agent_id: agent.into(),
                        name: agent.into(),
                        conversation,
                        account: "default".into(),
                        at: 0,
                    }],
                );
            }
            histories.insert(provider, history);
        }
        let scan = CallCache::default().scan_bound(
            home.path(),
            None,
            from - 2000..=from + 2000,
            &[],
            std::time::Instant::now() + Duration::from_secs(2),
            &|provider, conversation| {
                histories[provider]
                    .by_conversation
                    .get(conversation)
                    .map(|p| p[0].at)
            },
        );
        let answer = report(scan, histories, None, from, from + 2000, Some(true), true);
        assert_eq!(answer["complete"], true);
        let rows = answer["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        let agents = answer["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 2);
        for (agent, calls) in agents.iter().zip([4, 1]) {
            let models = agent["models"].as_array().unwrap();
            assert_eq!(models.len(), 2);
            for bucket in models {
                assert_eq!(bucket["calls"], calls);
                assert!(bucket["model"].is_null());
                assert!(bucket["modelTokens"].is_null());
            }
        }
        for row in rows {
            let lead = row["agentId"] == "lead";
            let calls = if lead { 4 } else { 1 };
            assert_eq!(row["calls"], calls);
            assert_eq!(row["input"], 7 * calls);
            assert_eq!(row["cached"], 3 * calls);
            assert_eq!(row["output"], 2 * calls);
            let parts = &row["breakdown"];
            assert_eq!(parts["itself"]["calls"], 1);
            assert_eq!(parts["forks"]["calls"], if lead { 2 } else { 0 });
            assert_eq!(parts["unknown"]["calls"], if lead { 1 } else { 0 });
            for field in ["calls", "input", "cached", "cacheWrite", "output"] {
                let values = ["itself", "forks", "unknown"].map(|key| &parts[key][field]);
                if field == "cacheWrite" && row["providerId"] == "codex" {
                    assert!(row[field].is_null() && values.iter().all(|n| n.is_null()));
                } else {
                    assert_eq!(
                        row[field],
                        values.iter().map(|n| n.as_u64().unwrap()).sum::<u64>()
                    );
                }
            }
        }
        assert_eq!(answer["previous"]["fromMs"], from - 2000);
        assert_eq!(answer["previous"]["toMs"], from - 1);
        assert_eq!(
            answer["previous"]["rows"][0]["breakdown"]["itself"]["calls"],
            1
        );
        for private in ["private", "lead-session", "worker-session", "jsonl"] {
            assert!(!answer.to_string().contains(private));
        }
    }

    #[test]
    fn four_logins_count_once_per_agent_with_a_separate_denominator_per_model_and_span() {
        let mut history = History::default();
        for (id, logins) in [("a", 4), ("b", 1), ("c", 1)] {
            history.by_conversation.insert(
                id.into(),
                (0..logins)
                    .map(|at| UsageBinding {
                        agent_id: id.into(),
                        name: "Same".into(),
                        account: format!("acc-{at}"),
                        conversation: id.into(),
                        at,
                    })
                    .collect(),
            );
        }
        let mut scan = Scan {
            complete: true,
            ..Scan::default()
        };
        let mut add = |id: &str, model: &str, at, n: u64, origin| {
            scan.calls.push(Call {
                provider: "claude",
                account: None,
                conversation: id.into(),
                at,
                origin,
                model: Some(model.into()),
                input: n - 3,
                cached: 1,
                output: 1,
                cache_write: Some(1),
                uncertain: false,
            });
        };
        add("a", "one", -1, 8, Origin::Itself);
        for at in 0..4 {
            let helper = at < 2;
            add(
                "a",
                "one",
                at,
                if helper { 20 } else { 10 },
                if helper { Origin::Fork } else { Origin::Itself },
            );
            add("b", "two", at, 12, Origin::Itself);
        }
        add("c", "one", 4, 40, Origin::Itself);
        let histories = BTreeMap::from([("claude", history)]);
        let limited = window(&scan, &histories, None, (0, 10), 3, true, true);
        assert_eq!(limited["complete"], false);
        let rows = limited["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(limited["agents"][0]["models"][0]["calls"], 2);
        let answer = report(scan, histories, None, 0, 10, Some(true), true);
        let agents = answer["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 3);
        assert_eq!(agents[0]["agentId"], "a");
        assert_eq!(agents[0]["loginCount"], 4);
        let one = &agents[0]["models"][0];
        assert_eq!(one["model"], "one");
        assert_eq!(one["modelTokens"], 100);
        assert_eq!(one["input"], 48);
        assert_eq!(one["breakdown"]["forks"]["input"], 34);
        assert_eq!(one["breakdown"]["forks"]["calls"], 2);
        assert_eq!(one["calls"], agents[1]["models"][0]["calls"]);
        assert_eq!(agents[1]["models"][0]["modelTokens"], 48);
        assert_eq!(
            answer["previous"]["agents"][0]["models"][0]["modelTokens"],
            8
        );
        assert_eq!(answer["rows"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn an_unreadable_older_log_does_not_make_the_recent_window_partial() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".claude/projects");
        std::fs::create_dir_all(&dir).unwrap();
        let file = std::fs::File::create(dir.join("bad.jsonl")).unwrap();
        use std::io::Write;
        writeln!(&file, "{{\"usage\":broken}}").unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_millis(5))
            .unwrap();
        let scan = CallCache::default().scan(home.path(), None, 0, 20);
        let answer = report(scan, BTreeMap::new(), None, 10, 20, Some(true), false);
        assert_eq!(answer["complete"], true);
        assert_eq!(answer["previous"]["complete"], false);
        assert_eq!(answer["previous"]["resumable"], false);
    }

    #[test]
    fn comparison_is_opt_in_and_requires_the_advertised_capability() {
        let mut body = json!({"schemaVersion":1,"hours":24});
        assert!(Request::parse(&body, &[]).unwrap().compare.is_none());
        assert!(!Request::parse(&body, &[COMPARE.into()]).unwrap().models);
        let both = [COMPARE.into(), MODELS.into()];
        assert!(Request::parse(&body, &both).unwrap().models);
        body["compare"] = json!(true);
        assert!(Request::parse(&body, &[]).is_err());
        assert_eq!(
            Request::parse(&body, &[COMPARE.into()]).unwrap().compare,
            Some(true)
        );
    }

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
            origin: Origin::Unknown,
            model: None,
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
            compactions: BTreeMap::new(),
            calls: vec![
                call("other", "home"),
                call("another", "home"),
                call("other", "work"),
                call("chat", "work"),
            ],
            bytes: 0,
            complete_after_ms: None,
            complete: true,
            resumable: false,
        };
        let answer = report(
            scan,
            BTreeMap::from([("claude", history)]),
            None,
            0,
            10,
            None,
            false,
        );
        let rows = answer["rows"].as_array().unwrap();
        assert!(answer.get("previous").is_none());
        assert!(answer.get("agents").is_none());
        assert!(rows.iter().all(|row| row.get("breakdown").is_none()));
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
