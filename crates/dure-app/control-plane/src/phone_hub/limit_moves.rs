//! Work can offer only the backend's own settled stops. The notice names
//! no target and carries no authority to restart anything.
use super::*;
use crate::phone_hub::notices::{random_hex, resolve};
use crate::{
    BackendDispatchError, agent_recovery, agent_runtime_projection, agent_runtime_transition_apply,
    agent_spawn_preview, now_ms,
};
use dure_app::{
    AgentRecoveryStore as _, AgentRuntimeTransitionStore as _, ProviderRecoveryAccountV1,
    ProviderRecoveryStore as _,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

const MAX_OFFERS: usize = 8;
const MAX_MEMBERS: usize = 64;

#[derive(Default)]
pub(crate) struct LimitMoves {
    book: Mutex<Book>,
    changing: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Book {
    // Launch choices are preview inputs. An unknown origin (including
    // after restart) never permits a move.
    automatic: VecDeque<(AgentIdV1, AgentExecutionProfileV1)>,
    offers: BTreeMap<String, Offer>,
}

#[derive(Clone, PartialEq)]
struct Member {
    agent: AgentIdV1,
    event: String,
    model: Option<String>,
    interaction: dure_app::AgentInteractionProfileV1,
}

#[derive(Clone)]
struct Offer {
    id: String,
    members: Vec<Member>,
    target: ProviderRecoveryAccountV1,
    source: AgentExecutionProfileV1,
    limit: LimitNotice,
    name: Option<String>,
    until: i64,
}

impl LimitMoves {
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn remember(&self, agent: &AgentIdV1, login: &AgentExecutionProfileV1) {
        let mut book = self.book();
        if book.automatic.len() == MAX_SENT {
            book.automatic.pop_front();
        }
        book.automatic.push_back((agent.clone(), login.clone()));
    }

    pub(crate) async fn list(
        &self,
        state: &ServiceState,
        now: i64,
        pinned: &[AgentIdV1],
    ) -> Vec<Value> {
        let offers = self
            .book()
            .offers
            .values()
            .filter(|o| o.until > now && !o.members.iter().any(|m| pinned.contains(&m.agent)))
            .cloned()
            .collect::<Vec<_>>();
        let mut shown = Vec::new();
        for offer in offers {
            if offer.listed(state).await {
                shown.push(json!({
                    "id": offer.id, "limit": offer.limit, "name": offer.name,
                    "target": shown_name(&redact(&offer.target.name).text)
                }));
            }
        }
        shown
    }

    async fn member(&self, state: &ServiceState, stop: &Stop) -> Option<Member> {
        if !self
            .book()
            .automatic
            .iter()
            .any(|(id, login)| id == &stop.agent && login == &stop.reading.login)
        {
            return None;
        }
        let selection = state
            .store
            .agent_runtime_selection(&stop.agent)
            .await
            .ok()??;
        if selection.revision != 1
            || selection.selected_by_operation_id.is_some()
            || selection.execution_profile != stop.reading.login
            || state
                .store
                .agent_recovery_pin(&stop.agent)
                .await
                .ok()?
                .is_some_and(|p| p.pinned)
        {
            return None;
        }
        Some(Member {
            agent: stop.agent.clone(),
            event: stop.event.clone(),
            interaction: selection.interaction_profile,
            model: selection.model.map(|m| m.as_str().to_owned()),
        })
    }

    pub(super) async fn refresh(
        &self,
        state: &ServiceState,
        groups: &BTreeMap<String, Vec<Stop>>,
        now: i64,
    ) {
        let Ok(_pass) = self.changing.try_lock() else {
            return;
        };
        let mut offers = BTreeMap::new();
        for (key, group) in groups {
            if offers.len() == MAX_OFFERS {
                break;
            }
            if group.len() > MAX_MEMBERS || group[0].reading.window.is_none() {
                continue;
            }
            let mut members = Vec::new();
            for stop in group {
                if let Some(member) = self.member(state, stop).await {
                    members.push(member);
                }
            }
            if members.is_empty() {
                continue;
            }
            let previous = self.book().offers.get(key).cloned();
            if let Some(offer) = previous.filter(|o| o.members == members && o.until > now)
                && offer.listed(state).await
            {
                offers.insert(key.clone(), offer);
                continue;
            }
            if let Some(mut offer) = prepare(state, &group[0].reading, members, now).await {
                if let Some(last) = self.book().offers.get(key)
                    && last.members == offer.members
                    && last.target == offer.target
                {
                    offer.id.clone_from(&last.id);
                }
                offers.insert(key.clone(), offer);
            }
        }
        self.book().offers = offers;
    }

    pub(crate) async fn apply(
        &self,
        state: &ServiceState,
        body: &Value,
    ) -> Result<Value, BackendDispatchError> {
        let id = body["limitMove"]
            .as_str()
            .ok_or("agent_runtime_transition_request_invalid")?;
        if *body != json!({"schemaVersion": 1, "limitMove": id}) || !state.is_mutation_authority() {
            return Err("agent_runtime_transition_request_invalid".into());
        }
        let _pass = self.changing.lock().await;
        let now = now_ms().map_err(|_| "agent_runtime_selection_stale")?;
        let (key, mut offer) = {
            let mut book = self.book();
            let key = book
                .offers
                .iter()
                .find(|(_, o)| o.id == id && o.until > now)
                .map(|(k, _)| k.clone())
                .ok_or("agent_runtime_selection_stale")?;
            let offer = book
                .offers
                .remove(&key)
                .ok_or("agent_runtime_selection_stale")?;
            (key, offer)
        };
        let mut moved = 0;
        let mut reason = None;
        let mut retry = Vec::new();
        for (index, member) in offer.members.iter().enumerate() {
            match self.switch(state, &key, &offer, member, index).await {
                Ok(()) => moved += 1,
                Err(code) => {
                    reason.get_or_insert(code);
                    if code != "changed" {
                        retry.push(member.clone());
                    }
                }
            }
        }
        let skipped = offer.members.len() - moved;
        // Never reuse the consumed id, even for a busy member. The next
        // Host pass reconciles these with the current stops.
        let mut result =
            json!({"schemaVersion": 1, "moved": moved, "skipped": skipped, "reason": reason});
        if !retry.is_empty()
            && offer.listed(state).await
            && let Ok(id) = random_hex()
        {
            offer.id = id;
            offer.limit.count = retry.len() as u16;
            offer.members = retry;
            offer.name = single_name(state, &offer.members).await;
            if moved > 0 && skipped == offer.members.len() {
                result["retryOfferId"] = json!(offer.id);
            }
            self.book().offers.insert(key, offer);
        }
        Ok(result)
    }

    async fn switch(
        &self,
        state: &ServiceState,
        key: &str,
        offer: &Offer,
        member: &Member,
        index: usize,
    ) -> Result<(), &'static str> {
        let agent = &member.agent;
        let _guard = state.agent_operations.try_acquire(agent).ok_or("busy")?;
        let now = now_ms().map_err(|_| "changed")?;
        if offer.limit.resets_at_ms.is_none_or(|reset| now >= reset) {
            return Err("changed");
        }
        let runtime = agent_runtime_projection::read_locked(state, agent)
            .await
            .map_err(|_| "changed")?;
        let runtime = crate::run_links::observed_child(runtime, false);
        let stop = current_on(state, agent, &member.event, None, now, runtime)
            .await
            .map_err(|_| "changed")?;
        if stop.window() != key
            || !matches!(
                stop.reading.stop.recovery,
                LimitRecovery::LeavesStopped | LimitRecovery::Undecided
            )
            || self.member(state, &stop).await.as_ref() != Some(member)
            || stop.muted(
                state,
                state
                    .store
                    .agent_mutes_of(std::slice::from_ref(agent))
                    .await
                    .map_err(|_| "changed")?
                    .first()
                    .map(|m| m.muted),
            )
        {
            return Err("changed");
        }
        let target = target(state, &stop.reading, &offer.members, now)
            .await
            .ok_or("changed")?;
        if target != offer.target {
            return Err("changed");
        }
        let body =
            agent_recovery::switch_body(agent, member.interaction, 1, target.execution_profile());
        let request = format!("limit-move-{}-{index}", offer.id);
        Box::pin(agent_runtime_transition_apply::apply_locked(
            state, &request, body,
        ))
        .await
        .map(|_| ())
        .map_err(|_| "failed")
    }
}

impl Offer {
    // A policy edit or rename invalidates even a recently checked login.
    async fn listed(&self, state: &ServiceState) -> bool {
        let provider = &self.target.profile.provider_id;
        let Ok(Some(policy)) = state.store.provider_recovery_policy(provider).await else {
            return false;
        };
        policy.enabled
            && policy.shares(&self.source)
            && policy.shares(&self.target.execution_profile())
            && account_name(state, provider, &self.target.execution_profile())
                .await
                .ok()
                .flatten()
                .as_ref()
                == Some(&self.target.name)
    }
}

async fn target(
    state: &ServiceState,
    reading: &LimitReading,
    members: &[Member],
    now: i64,
) -> Option<ProviderRecoveryAccountV1> {
    let models: Vec<_> = members.iter().map(|m| m.model.clone()).collect();
    let mut target = agent_spawn_preview::alternative(
        state,
        &reading.provider,
        &reading.login,
        models.first()?.as_deref(),
        Some((reading.window.as_ref()?, &models)),
        now,
    )
    .await?;
    target.name = account_name(state, &reading.provider, &target.execution_profile())
        .await
        .ok()??;
    Some(target)
}

async fn single_name(state: &ServiceState, members: &[Member]) -> Option<String> {
    if members.len() == 1 {
        let claim = crate::caller_agent_claim::CallerAgentClaimV1 {
            agent_id: Some(members[0].agent.clone()),
            session: None,
        };
        Some(shown_name(
            &redact(&resolve(state, &claim).await?.name).text,
        ))
    } else {
        None
    }
}

async fn prepare(
    state: &ServiceState,
    reading: &LimitReading,
    members: Vec<Member>,
    now: i64,
) -> Option<Offer> {
    let target = tokio::time::timeout(
        std::time::Duration::from_millis(650),
        target(state, reading, &members, now),
    )
    .await
    .ok()??;
    if target.name.is_empty() || target.name == target.profile.reference_id {
        return None;
    }
    let name = single_name(state, &members).await;
    let account = limit_account(state, reading).await?;
    let limit = LimitNotice::new(reading, &account, members.len() as u16, None);
    Some(Offer {
        id: random_hex().ok()?,
        members,
        target,
        source: reading.login.clone(),
        limit,
        name,
        until: reading.stop.resets_at_ms?.min(now + 60_000),
    })
}

#[cfg(test)]
impl LimitMoves {
    pub(crate) async fn observe_failed_chats(&self, state: &ServiceState, agents: &[AgentIdV1]) {
        use dure_app::AgentTimelineStore as _;
        let mut groups = BTreeMap::<String, Vec<Stop>>::new();
        let now = now_ms().unwrap();
        for agent in agents {
            let binding = state
                .store
                .agent_interaction_for_agent(agent)
                .await
                .unwrap()
                .unwrap();
            let epoch = chat_count(
                binding.interaction_session_id.as_str(),
                binding.timeline_epoch.as_str(),
            );
            let event = event_id(agent.as_str(), &epoch, "limited-failure");
            let stop = current(state, agent, &event, None, now)
                .await
                .ok()
                .expect("current stop");
            assert!(stop.reading.window.is_some());
            groups.entry(stop.window()).or_default().push(stop);
        }
        self.refresh(state, &groups, now).await;
    }
}
