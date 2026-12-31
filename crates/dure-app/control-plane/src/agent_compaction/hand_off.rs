//! A handoff is an ordinary linked Run or one message to an idle direct
//! report. Reserve that choice before either effect, including a terminal
//! write for which the sender may never get a receipt.
use super::*;
use crate::{
    agent_inbox::Handed,
    agent_manager::{HandOffWorkers, manager_of},
    agent_runtime_projection::{AgentRuntimeObservedV1, read_from},
    agent_spawn_support::store_error,
    caller_agent_claim::CallerAgentClaimV1,
};
use dure_app::{
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnPromptDigestV1, DomainStore,
    ProviderPermissionModeV1,
};
use dure_app_sqlite::HandOffRequest;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const OPERATION: &str = "agent_runtime.hand_off.v1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    caller: CallerAgentClaimV1,
    brief: String,
    issue: Option<String>,
    reporters: BTreeSet<AgentIdV1>,
    #[serde(default)]
    workers: BTreeSet<AgentIdV1>,
    reuse: Option<AgentIdV1>,
    #[serde(default)]
    claimed: bool,
    retry_key: String,
    finish: Option<String>,
}

fn invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_spawn_request_invalid")
}

fn hash(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

fn ids(reports: &BTreeSet<AgentIdV1>) -> String {
    reports
        .iter()
        .map(AgentIdV1::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

async fn name(state: &ServiceState, id: &AgentIdV1) -> Result<String, BackendDispatchError> {
    let name = state
        .store
        .given_agent_names(std::slice::from_ref(id))
        .await
        .map_err(store_error)?
        .pop()
        .and_then(|(_, n)| n);
    if let Some(name) = name {
        return Ok(name);
    }
    Ok(state
        .store
        .agent(id)
        .await
        .map_err(store_error)?
        .map_or_else(|| id.to_string(), |agent| agent.display_name))
}

async fn current(
    state: &ServiceState,
    id: &AgentIdV1,
    now: i64,
) -> Result<(String, Option<i64>), BackendDispatchError> {
    let Some(slot) = bound(state, id, false, false).await else {
        return Ok((String::new(), None));
    };
    let mut track = slot.lock().await;
    track.update(state, id, now, true).await;
    if !track.recovered {
        return Err("agent_runtime_observation_store_failed".into());
    }
    let episode = &track.episode;
    Ok((
        notice_prefix(id, &track.conversation),
        (!episode.key.is_empty() && now < episode.until + WINDOW).then_some(episode.started),
    ))
}

#[derive(Clone, Copy)]
enum Recipient {
    Reporter,
    Reuse { with_workers: bool },
}

impl Recipient {
    async fn allowed(
        self,
        state: &ServiceState,
        agent: &AgentIdV1,
        to: &AgentIdV1,
    ) -> Result<bool, BackendDispatchError> {
        match self {
            Self::Reuse { with_workers: true } => {
                crate::agent_manager::entrusted(&state.store, agent, to).await
            }
            _ => Ok(manager_of(&state.store, to).await?.as_ref() == Some(agent)),
        }
    }
}

async fn tell(
    state: &ServiceState,
    agent: &AgentIdV1,
    to: &AgentIdV1,
    key: &str,
    text: &str,
    recipient: Recipient,
) -> Result<bool, BackendDispatchError> {
    // Recheck each relationship at dispatch. A reporter may have moved
    // while the new Run started. Never redirect unrelated work.
    if !recipient.allowed(state, agent, to).await? {
        return Ok(false);
    }
    let target = ChildParent::Agent {
        agent_id: to.clone(),
        session: None,
    };
    let Some(inbox) = AgentInbox::of(state, &target).await? else {
        return Ok(false);
    };
    let input_id = format!("hand-{}", hash(format!("{key}:{to}").as_bytes()));
    let message = InboxMessage {
        ids: InboxMessageIds {
            interaction_id: format!("message.{input_id}"),
            input_id,
        },
        title: format!("Work from {agent}"),
        markdown: format!("[From agent {agent}. No approvals transfer.]\n{text}"),
        from: None,
        hearing: match recipient {
            Recipient::Reuse { .. } => Hearing::NextTurn,
            Recipient::Reporter => Hearing::OwnTurn,
        },
        chat_notice: None,
    };
    Ok(matches!(inbox.hand(state, message).await?, Handed::Taken))
}

async fn confirmed(
    state: &ServiceState,
    agent: &AgentIdV1,
    key: &str,
    brief: &str,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    let Some(receipt) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(key)
        .await
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    let request = &receipt.plan.request;
    if request.parent_agent.as_ref().map(|p| &p.agent_id) != Some(agent)
        || request.prompt_digest.as_ref() != Some(&AgentSpawnPromptDigestV1::sha256(brief))
        || request.permission_mode != ProviderPermissionModeV1::Default
    {
        return Err(invalid());
    }
    Ok((receipt.state == AgentSpawnJournalStateV1::Succeeded).then_some(receipt.plan.agent_id))
}

/// Validates a queued `--hand-off` request against the caller's pending
/// reservation and direct-report list before storing it in `agent_start_queue`.
pub(crate) async fn prepare_queued(
    state: &ServiceState,
    caller: &AgentIdV1,
    key: &str,
    brief: &str,
    reporters: &[AgentIdV1],
    workers: &[AgentIdV1],
) -> Result<Option<dure_app::QueuedHandOffV1>, BackendDispatchError> {
    if reporters.len() > 32 || workers.len() > 32 {
        return Err(invalid());
    }
    let pending = state
        .store
        .pending_hand_off(caller, key)
        .await
        .map_err(store_error)?;
    if !pending {
        if !reporters.is_empty() || !workers.is_empty() {
            return Err(invalid());
        }
        return Ok(None);
    }
    let Some(summary) = brief.lines().find(|line| !line.trim().is_empty()) else {
        return Err(invalid());
    };
    let mut unique = BTreeSet::new();
    for report in reporters {
        if manager_of(&state.store, report).await?.as_ref() != Some(caller) {
            return Err(invalid());
        }
        unique.insert(report.clone());
    }
    for worker in workers {
        if crate::agent_manager::receiving(&state.store, worker)
            .await?
            .as_ref()
            != Some(caller)
        {
            return Err(invalid());
        }
    }
    Ok(Some(dure_app::QueuedHandOffV1 {
        caller_agent_id: caller.clone(),
        summary: summary.to_owned(),
        reporters: unique.into_iter().collect(),
        workers: workers.iter().cloned().collect(),
    }))
}

/// Atomically marks a hand-off completed for `to` and notifies direct reports
/// once (only the winner of the SQLite `WHERE recipient IS NULL` update sends).
pub(crate) async fn complete_for_recipient(
    state: &ServiceState,
    agent: &AgentIdV1,
    key: &str,
    to: &AgentIdV1,
    summary: &str,
    mut pending: BTreeSet<AgentIdV1>,
    workers: HandOffWorkers<'_>,
) -> Result<Value, BackendDispatchError> {
    let won = state
        .store
        .complete_hand_off(
            agent,
            key,
            to,
            summary,
            &ids(&pending),
            now_ms().map_err(|_| "backend_clock_invalid")?,
        )
        .await
        .map_err(store_error)?;
    if won {
        state.agent_runtime_changes.announce(agent);
        let had_reporters = !pending.is_empty();
        for reporter in pending.clone() {
            let note = format!(
                "Send future reports on this work to {to} with `dure send {to}`. Other work stays with {agent}.\n{summary}"
            );
            if matches!(
                tell(state, agent, &reporter, key, &note, Recipient::Reporter).await,
                Ok(true)
            ) {
                pending.remove(&reporter);
            }
        }
        if had_reporters {
            state
                .store
                .hand_off_reporters_left(agent, key, &ids(&pending))
                .await
                .map_err(store_error)?;
        }
    }
    // After a restart the recipient can be known while some workers
    // still lack receipts. Each move records its own receipt atomically.
    let mut answer = json!({"state":"handed","agentId":to,"pending":ids(&pending),"replay":!won});
    crate::agent_manager::hand_off_workers(state, agent, key, to, workers, &mut answer).await?;
    Ok(answer)
}

pub(crate) async fn apply(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let r: Request = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    let Some(summary) = r.brief.lines().find(|line| !line.trim().is_empty()) else {
        return Err(invalid());
    };
    if r.schema_version != 1
        || r.brief.len() > 16 * 1024
        || body
            .get("workers")
            .and_then(Value::as_array)
            .is_some_and(|workers| workers.len() > 32)
        || r.reporters.len() > 32
        || !crate::valid_token(&r.retry_key)
        || r.finish.as_ref().is_some_and(|k| !crate::valid_token(k))
        || r.brief
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    {
        return Err(invalid());
    }
    let agent = if r.workers.is_empty() {
        r.caller.agent(state).await
    } else {
        crate::agent_manager::caller(state, Some(&r.caller)).await?
    }
    .ok_or_else(invalid)?;
    let AgentRuntimeObservedV1::Stable { selection, .. } = read_from(&state.store, &agent).await?
    else {
        return Ok(json!({"state":"unavailable"}));
    };
    if selection.permission_mode == ProviderPermissionModeV1::Plan {
        return Ok(json!({"state":"plan"}));
    }
    let now = now_ms().map_err(|_| "backend_clock_invalid")?;
    let (conversation, episode) = current(state, &agent, now).await?;
    let fingerprint = hash(
        &if r.workers.is_empty() {
            serde_json::to_vec(&(&r.brief, &r.issue, &r.reporters))
        } else {
            serde_json::to_vec(&(&r.brief, &r.issue, &r.reporters, &r.workers))
        }
        .map_err(|_| invalid())?,
    );
    let scope = episode.map_or_else(
        || format!("run:{}", r.retry_key),
        |start| format!("episode:{conversation}:{start}"),
    );
    let key = format!("split-{}", hash(format!("{agent}:{scope}").as_bytes()));
    let key = r.finish.as_deref().unwrap_or(&key);
    for report in &r.reporters {
        if manager_of(&state.store, report).await?.as_ref() != Some(&agent)
            && !(r.workers.contains(report)
                && state
                    .store
                    .hand_off_workers(&agent, key)
                    .await
                    .map_err(store_error)?
                    .contains(report))
        {
            return Ok(json!({"state":"unrelated","agentId":report}));
        }
    }
    let reuse = Recipient::Reuse {
        with_workers: !r.workers.is_empty(),
    };
    if let Some(to) = &r.reuse {
        if r.workers.contains(to)
            || r.reporters.contains(to)
            || !reuse.allowed(state, &agent, to).await?
        {
            return Ok(json!({"state":"unrelated","agentId":to}));
        }
        let AgentRuntimeObservedV1::Stable {
            selection: worker, ..
        } = read_from(&state.store, to).await?
        else {
            return Ok(json!({"state":"unavailable"}));
        };
        if !selection
            .permission_mode
            .this_or_stricter()
            .any(|mode| mode == worker.permission_mode)
        {
            return Ok(json!({"state":"permissions","agentId":to}));
        }
    }
    let Some(row) = state
        .store
        .reserve_hand_off(
            &agent,
            HandOffRequest {
                key,
                fingerprint: &fingerprint,
                conversation: &conversation,
                episode,
                reuse: r.reuse.as_ref(),
                lookup_only: r.claimed || r.finish.is_some(),
                now,
            },
        )
        .await
        .map_err(store_error)?
    else {
        return Ok(json!({"state": if r.claimed {"claimed"} else {"pending"}}));
    };
    let key = &row.key;
    let same = row.fingerprint == fingerprint;
    if let Some(id) = row.recipient {
        let id = AgentIdV1::new(id).map_err(|_| invalid())?;
        let mut answer = json!({"state":if same{"handed"}else{"already"},"agentId":id,"name":name(state,&id).await?,
            "pending":row.reporters_pending.unwrap_or_default(),"replay":true});
        if same {
            crate::agent_manager::hand_off_workers(
                state,
                &agent,
                key,
                &id,
                HandOffWorkers::Direct(&r.workers),
                &mut answer,
            )
            .await?;
        }
        return Ok(answer);
    }
    if !same {
        return Ok(json!({"state":"pending","key":key}));
    }
    let to = if let Some(id) = row.reuse_id {
        let id = AgentIdV1::new(id).map_err(|_| invalid())?;
        if !row.fresh
            || r.finish.is_some()
            || !matches!(
                tell(state, &agent, &id, key, &r.brief, reuse).await,
                Ok(true)
            )
        {
            return Ok(json!({"state":"uncertain","agentId":id}));
        }
        id
    } else if let Some(to) = confirmed(state, &agent, key, &r.brief).await? {
        to
    } else {
        return Ok(
            json!({"state":if r.finish.is_none() && !r.claimed && r.reuse.is_none() {"start"}else{"pending"},"key":key}),
        );
    };
    let mut answer = complete_for_recipient(
        state,
        &agent,
        key,
        &to,
        summary,
        r.reporters,
        HandOffWorkers::Direct(&r.workers),
    )
    .await?;
    answer["name"] = json!(name(state, &to).await?);
    Ok(answer)
}

/// The newest confirmed handoff has the same lifetime as the load figures.
pub(super) async fn show(
    state: &ServiceState,
    id: &AgentIdV1,
    now: i64,
    answer: &mut Value,
) -> Result<(), BackendDispatchError> {
    let Some((to, hand, until)) = recent(state, id, now).await? else {
        return Ok(());
    };
    let mut value = json!({"agentId":to,"work":hand.work,"name":hand.name});
    if let Some(workers) = hand.workers {
        value["workers"] = json!(workers);
    }
    if answer.get("load").is_none() {
        answer["load"] = json!({"todayCompactionCount":0,"todayHeldUpSeconds":0,"heldUpSeconds":0,"untilMs":until});
    }
    let load = &mut answer["load"];
    if load["untilMs"].as_i64().is_none_or(|n| n == 0 || n > until) {
        load["untilMs"] = json!(until)
    }
    load["handOff"] = value;
    Ok(())
}

pub(super) async fn recent(
    state: &ServiceState,
    id: &AgentIdV1,
    now: i64,
) -> Result<Option<(AgentIdV1, dure_hub_protocol::agent_context::HandOff, i64)>, BackendDispatchError>
{
    let Some((to, work, at, workers)) = state
        .store
        .recent_hand_off(id, now - WINDOW)
        .await
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    let to = AgentIdV1::new(to).map_err(|_| invalid())?;
    let hand = dure_hub_protocol::agent_context::HandOff {
        name: name(state, &to).await?,
        work: first_sentence(&work).to_owned(),
        workers: (workers > 0).then_some(workers),
    };
    Ok(Some((to, hand, at + WINDOW)))
}

/// Shorten on read so previously stored first lines look the same on both clients.
fn first_sentence(work: &str) -> &str {
    let line = work.split(['\r', '\n']).next().unwrap_or_default();
    for (at, mark) in line.match_indices(['.', '!', '?', '。', '！', '？']) {
        let end = at + mark.len();
        // Interior dots in versions and file names have no following space.
        if !line[end..].starts_with(char::is_whitespace) {
            continue;
        }
        if mark == "." {
            let before = &line[..at];
            let word = before
                .rsplit(char::is_whitespace)
                .next()
                .unwrap_or_default()
                .trim_start_matches(['(', '[', '"']);
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            if ["e.g", "i.e", "etc", "vs", "approx", "cf"]
                .iter()
                .any(|abbr| word.eq_ignore_ascii_case(abbr))
                || (word.eq_ignore_ascii_case("no")
                    && line[end..]
                        .trim_start()
                        .starts_with(|c: char| c.is_ascii_digit()))
                || word.rsplit_once('#').is_some_and(|(_, id)| digits(id))
                || digits(before.trim_start())
            {
                continue;
            }
        }
        return &line[..end];
    }
    line
}

#[tokio::test]
async fn desktop_and_phone_quote_the_first_sentence_of_stored_hand_offs() {
    let (_root, state, _, _) = crate::service_fixture::fixture(vec![]).await;
    let now = now_ms().unwrap();
    let to = AgentIdV1::new("sam").unwrap();
    let cases = [
        ("Review the tests. Then run them.", "Review the tests."),
        ("Try again! Then stop.", "Try again!"),
        ("Is it ready? Check twice.", "Is it ready?"),
        (
            "테스트를 확인하세요. 결과를 알려 주세요.",
            "테스트를 확인하세요.",
        ),
        ("确认。 继续。", "确认。"),
        ("注意！ 続けて。", "注意！"),
        ("完了？ 次へ。", "完了？"),
        ("Use e.g. Rust. Next.", "Use e.g. Rust."),
        ("Test i.e. verify it. Next.", "Test i.e. verify it."),
        ("Compare A vs. B. Then stop.", "Compare A vs. B."),
        (
            "Wait approx. ten minutes. Next.",
            "Wait approx. ten minutes.",
        ),
        ("See cf. section 3. Next.", "See cf. section 3."),
        ("Fix issue no. 12 today. Next.", "Fix issue no. 12 today."),
        ("The answer is no. Then stop.", "The answer is no."),
        (
            "Fix typos etc. before release. Next.",
            "Fix typos etc. before release.",
        ),
        ("Check v1.2 now. Next.", "Check v1.2 now."),
        (
            "Check #12. before #13. today. Next.",
            "Check #12. before #13. today.",
        ),
        ("Edit src/foo.test.ts. Next.", "Edit src/foo.test.ts."),
        ("1. Check the change. Next.", "1. Check the change."),
        ("First line\r\nSecond line.", "First line"),
        ("No sentence ending", "No sentence ending"),
    ];
    let mut quotes = Vec::new();
    for (index, (brief, _)) in cases.iter().enumerate() {
        let id = AgentIdV1::new(format!("parent-{index}")).unwrap();
        let request = HandOffRequest {
            key: "key",
            fingerprint: "brief",
            conversation: "chat",
            episode: None,
            lookup_only: false,
            reuse: None,
            now,
        };
        state
            .store
            .reserve_hand_off(&id, request)
            .await
            .unwrap()
            .unwrap();
        assert!(
            state
                .store
                .complete_hand_off(&id, "key", &to, brief, "[]", now)
                .await
                .unwrap()
        );

        let mut desktop = json!({});
        show(&state, &id, now, &mut desktop).await.unwrap();
        let (phone, _) = super::phone::reading(&state, &id).await.unwrap();
        let work = phone.unwrap().hand_off.unwrap().work;
        assert_eq!(desktop["load"]["handOff"]["work"], work);
        assert_eq!(
            state
                .store
                .recent_hand_off(&id, 0)
                .await
                .unwrap()
                .unwrap()
                .1,
            *brief
        );
        quotes.push(work);
    }
    assert_eq!(quotes, cases.map(|(_, expected)| expected));
}
