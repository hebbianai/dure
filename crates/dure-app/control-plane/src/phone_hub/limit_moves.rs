//! Work can offer only the backend's own settled stops. The notice names
//! no target and carries no authority to restart anything.
use super::*;
use crate::phone_hub::notice_record::MAX_IDS;
use crate::phone_hub::notices::random_hex;
use crate::{
    BackendDispatchError, agent_recovery, agent_runtime_projection, agent_runtime_transition_apply,
    agent_spawn_preview, now_ms,
};
use dure_app::{
    AgentRecoveryStore as _, AgentRuntimeTransitionStore as _, DomainStore as _,
    ProviderRecoveryAccountV1,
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
    limit: LimitNotice,
    until: i64,
}

impl LimitMoves {
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn remember(&self, agent: &AgentIdV1, login: &AgentExecutionProfileV1) {
        let mut book = self.book();
        if book.automatic.len() == MAX_IDS {
            book.automatic.pop_front();
        }
        book.automatic.push_back((agent.clone(), login.clone()));
    }

    pub(crate) async fn list(&self, state: &ServiceState, now: i64) -> Vec<Value> {
        let offers = self.book().offers.clone();
        let mut shown = Vec::new();
        for (key, offer) in offers {
            if offer.until > now && self.available(state, &key, &offer, now).await.is_some() {
                shown.push(json!({
                    "id": offer.id, "limit": offer.limit, "name": single_name(state, &offer.members).await,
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
        let store = &state.store;
        let agent = &stop.agent;
        let selection = store.agent_runtime_selection(agent).await.ok()??;
        let pin = store.agent_recovery_pin(agent).await.ok()?;
        if selection.revision != 1
            || selection.selected_by_operation_id.is_some()
            || selection.execution_profile != stop.reading.login
            || pin.is_some_and(|p| p.pinned)
        {
            return None;
        }
        Some(Member {
            agent: stop.agent.clone(),
            event: stop.event.clone(),
            interaction: selection.interaction_profile,
            model: crate::agent_runtime_transition_apply::successor_model(state, &selection).await,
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
            let reading = &group[0].reading;
            let old = self.book().offers.get(key).cloned();
            let previous = old.filter(|o| o.members == members);
            let provider = &reading.provider;
            if let Some(offer) = &previous
                && offer.until > now
                && let Ok(Some(name)) =
                    account_name(&state.store, provider, &offer.target.execution_profile()).await
                && name == offer.target.name
            {
                offers.insert(key.clone(), offer.clone());
            } else if let Some(mut offer) = prepare(state, reading, members, now).await {
                if let Some(last) = previous.filter(|o| o.target == offer.target) {
                    offer.id = last.id;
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
            book.offers
                .remove_entry(&key)
                .ok_or("agent_runtime_selection_stale")?
        };
        let mut moved = 0;
        let mut reason = None;
        let mut retry = Vec::new();
        for (index, member) in offer.members.iter().enumerate() {
            match self.switch(state, &key, &offer, member, index).await {
                Ok(()) => moved += 1,
                Err(code) => {
                    // A group with different outcomes has no single specific cause.
                    reason = Some(if reason.is_some_and(|prior| prior != code) {
                        "failed"
                    } else {
                        code
                    });
                    if code == "busy" {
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
            && let Ok(now) = now_ms()
            && let Some(until) = deadline(offer.limit.resets_at_ms, now)
            && let Ok(id) = random_hex()
        {
            offer.id = id;
            offer.limit.count = retry.len() as u16;
            offer.members = retry;
            offer.until = until;
            if self.available(state, &key, &offer, now).await.is_some() {
                if moved > 0 && skipped == offer.members.len() {
                    result["retryOfferId"] = json!(offer.id);
                }
                self.book().offers.insert(key, offer);
            }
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
        self.check(state, key, member, &stop)
            .await
            .ok_or("changed")?;
        let target = target(state, &stop.reading, &offer.members, Some(offer), now)
            .await
            .ok_or("changed")?;
        if target != offer.target {
            return Err("changed");
        }
        let body =
            agent_recovery::switch_body(agent, member.interaction, 1, target.execution_profile());
        let request = format!("limit-move-{}-{index}", offer.id);
        let apply = agent_runtime_transition_apply::apply_locked(state, &request, body);
        if Box::pin(apply).await.is_ok() {
            return Ok(());
        }
        // An interrupted journaled switch can still commit. Only count a
        // settled target and leave all pending transitions to recovery.
        match agent_runtime_projection::read_locked(state, agent).await {
            Ok(agent_runtime_projection::AgentRuntimeObservedV1::Stable { selection, .. })
                if selection.execution_profile == target.execution_profile() =>
            {
                Ok(())
            }
            _ => Err("failed"),
        }
    }

    async fn check(
        &self,
        state: &ServiceState,
        key: &str,
        member: &Member,
        stop: &Stop,
    ) -> Option<()> {
        let agents = std::slice::from_ref(&member.agent);
        let mutes = state.store.agent_mutes_of(agents).await.ok()?;
        if stop.window() != key
            || !matches!(
                stop.reading.stop.recovery,
                LimitRecovery::LeavesStopped
                    | LimitRecovery::Undecided
                    | LimitRecovery::AwaitsReading
            )
            || self.member(state, stop).await.as_ref() != Some(member)
            || stop.muted(state, mutes.first().map(|m| m.muted))
        {
            return None;
        }
        Some(())
    }

    async fn available(
        &self,
        state: &ServiceState,
        key: &str,
        offer: &Offer,
        now: i64,
    ) -> Option<()> {
        let mut reading = None;
        for member in &offer.members {
            let stop = current(state, &member.agent, &member.event, None, now)
                .await
                .ok()?;
            self.check(state, key, member, &stop).await?;
            reading = Some(stop.reading);
        }
        let selected = target(state, &reading?, &offer.members, Some(offer), now).await?;
        (selected == offer.target).then_some(())
    }
}

/// The account to offer `members`; for an `offer` that was made, its own
/// while that may still be used. The members one press moved already count as
/// arrivals there, so ranking again would leave the last ones stopped.
async fn target(
    state: &ServiceState,
    reading: &LimitReading,
    members: &[Member],
    offer: Option<&Offer>,
    now: i64,
) -> Option<ProviderRecoveryAccountV1> {
    let models: Vec<_> = members.iter().map(|m| m.model.clone()).collect();
    let lookup = agent_spawn_preview::candidate(
        state,
        &reading.provider,
        &reading.login,
        models.first()?.as_deref(),
        now,
        agent_spawn_preview::Need::Move {
            agent: &members.first()?.agent,
            limit: Some((reading.window.as_ref()?, &models)),
            offered: offer.map(|offer| &offer.target.profile),
            terminal: members
                .iter()
                .any(|m| m.interaction == dure_app::AgentInteractionProfileV1::NativeCli),
        },
    );
    let mut target = tokio::time::timeout(std::time::Duration::from_millis(650), lookup)
        .await
        .ok()??;
    // Verify the chosen account is allowed by EVERY member's project account
    // set, not only the first member in the group.
    let target_login = target.execution_profile();
    for member in members.iter().skip(1) {
        let member_set = crate::project_accounts::effective_set_for_agent(state, &member.agent)
            .await
            .ok()?;
        if crate::project_accounts::check_account_start(
            state,
            &member_set,
            &reading.provider,
            &target_login,
            now,
            false,
        )
        .await
        .is_err()
        {
            return None;
        }
    }
    target.name = account_name(&state.store, &reading.provider, &target_login)
        .await
        .ok()??;
    Some(target)
}

async fn single_name(state: &ServiceState, members: &[Member]) -> Option<String> {
    let [member] = members else { return None };
    let agent = state.store.agent(&member.agent).await.ok()??;
    let name = state.phone_hub.agent_name(&state.store, agent).await;
    Some(shown_name(&redact(&name).text))
}

fn deadline(reset: Option<i64>, now: i64) -> Option<i64> {
    reset.filter(|at| *at > now).map(|at| at.min(now + 60_000))
}

async fn prepare(
    state: &ServiceState,
    reading: &LimitReading,
    members: Vec<Member>,
    now: i64,
) -> Option<Offer> {
    let target = target(state, reading, &members, None, now).await?;
    if target.name.is_empty() || target.name == target.profile.reference_id {
        return None;
    }
    let account = limit_account(state, reading).await?;
    let limit = LimitNotice::new(reading, &account, members.len() as u16, None);
    Some(Offer {
        id: random_hex().ok()?,
        members,
        target,
        limit,
        until: deadline(reading.stop.resets_at_ms, now)?,
    })
}

#[cfg(test)]
impl LimitMoves {
    pub(crate) fn expire_first_at(&self, until: i64) {
        self.book().offers.values_mut().next().unwrap().until = until;
    }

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
