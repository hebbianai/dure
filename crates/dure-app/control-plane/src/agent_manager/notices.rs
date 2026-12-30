//! A listing can differ from delivery (old clients and top level). Check
//! both graphs under the move lock, using only evidence this backend kept.
use super::*;
use dure_app::{AgentSpawnJournalStore, ChildResultNotifyV1};

pub(crate) async fn caller(
    state: &ServiceState,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    let Some(claim) = claim else { return Ok(None) };
    if !claim.is_valid() {
        return Err(request_invalid());
    }
    if let Some(session) = &claim.session {
        let owners = crate::agent_runtime_session_lookup::session_owners(
            state,
            &session.session_id,
            Some(&session.workspace_id),
            2,
        )
        .await
        .ok_or_else(unavailable)?;
        let ambiguous = || BackendDispatchError::terminal("agent_manager_ambiguous_caller");
        let bound = match owners.as_slice() {
            [owner] => Some(owner.binding.agent_id.clone()),
            [] => {
                let history = state
                    .store
                    .recorded_session_agents(std::slice::from_ref(session))
                    .await
                    .map_err(|_| unavailable())?;
                let mut owners = history
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect::<BTreeSet<_>>();
                if owners.len() > 1 {
                    return Err(ambiguous());
                }
                owners.pop_first()
            }
            _ => return Err(ambiguous()),
        };
        if claim.agent_id.is_some() && claim.agent_id != bound {
            return Err(request_invalid());
        }
        return Ok(bound);
    }
    Ok(claim.agent_id.clone())
}

async fn starting(
    store: &SqliteDomainStore,
    id: &AgentIdV1,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    Ok(run_parent(store, id)
        .await?
        .and_then(|p| RowManager::from(p).agent()))
}

pub(crate) async fn entrusted(
    store: &SqliteDomainStore,
    by: &AgentIdV1,
    target: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    Ok(starting(store, target).await?.as_ref() == Some(by)
        || store
            .handed_to(by, target)
            .await
            .map_err(|_| unavailable())?)
}

pub(super) async fn name(
    store: &SqliteDomainStore,
    id: &AgentIdV1,
) -> Result<String, BackendDispatchError> {
    Ok(match agent_name::called_now(store, id).await? {
        Some(name) => name,
        None => store
            .agent(id)
            .await
            .map_err(|_| unavailable())?
            .map_or_else(|| id.to_string(), |a| a.display_name),
    })
}

pub(super) async fn refusal_details(
    store: &SqliteDomainStore,
    child: &AgentIdV1,
    parent: &AgentIdV1,
) -> Option<Value> {
    Some(json!({
        "workerId": child, "workerName": name(store, child).await.ok()?,
        "parentId": parent, "parentName": name(store, parent).await.ok()?,
    }))
}

pub(crate) async fn receiving(
    store: &SqliteDomainStore,
    id: &AgentIdV1,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    match crate::run_links::NoticeParents::read(store)
        .await?
        .moved(id)
    {
        Some(parent) => Ok(Some(parent.clone())),
        None => starting(store, id).await,
    }
}

pub(crate) async fn can_receive(
    store: &SqliteDomainStore,
    id: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    Ok(store.agent_present(id).await.map_err(|_| unavailable())?
        && !crate::agent_runtime_projection::read_from(store, id)
            .await
            .map_err(|_| unavailable())?
            .is_removed())
}

#[derive(Default)]
pub(super) struct Plan {
    pub moves: Vec<NoticeMove>,
    pub listing_only: Vec<AgentIdV1>,
    pub unchanged_results: Vec<AgentIdV1>,
    pub quiet: Vec<AgentIdV1>,
    pub retained: BTreeMap<AgentIdV1, AgentIdV1>,
    pub names: BTreeMap<AgentIdV1, Option<String>>,
}

/// A CLI on another computer can change only the list. Missing facts
/// about recipients must not prevent an older client recording a choice.
pub(super) async fn listing_recipients(
    state: &ServiceState,
    agents: &[AgentIdV1],
    plan: &mut Plan,
) {
    use crate::child_result_delivery::ChildParent;
    use crate::run_links::{LinkedParent, NoticeParents};

    let store = &state.store;
    let Ok(routes) = NoticeParents::read(store).await else {
        return;
    };
    for child in agents {
        let Ok(Some(run)) = store.agent_spawn_receipt_by_agent_id(child).await else {
            continue;
        };
        let Some(recorded) = LinkedParent::of(&run.plan.request) else {
            continue;
        };
        let Ok(policy) = crate::child_result_policy::notify(state, &run.operation_id).await else {
            continue;
        };
        if policy == ChildResultNotifyV1::None {
            plan.listing_only.push(child.clone());
            continue;
        }
        let parent = match routes.current(child, &recorded) {
            LinkedParent::Here(ChildParent::Agent { agent_id, .. }) => agent_id,
            LinkedParent::Here(ChildParent::Session(session)) => {
                let Ok(Some(lead)) =
                    agent_spawn_parents::session_lead(store, &session, child).await
                else {
                    continue;
                };
                lead
            }
            LinkedParent::Client(client) => {
                // Never look up a foreign ID among this backend's agents.
                plan.names.insert(client.agent_id.clone(), None);
                plan.retained.insert(child.clone(), client.agent_id);
                continue;
            }
        };
        match can_receive(store, &parent).await {
            Ok(true) => {
                plan.retained.insert(child.clone(), parent);
            }
            Ok(false) => plan.listing_only.push(child.clone()),
            Err(_) => continue,
        }
    }
}

pub(super) async fn plan(
    state: &ServiceState,
    agents: &[AgentIdV1],
    choice: &AgentManagerChoiceV1,
    caller: Option<&AgentIdV1>,
) -> Result<Plan, BackendDispatchError> {
    let store = &state.store;
    let parents = crate::run_links::NoticeParents::read(store).await?;
    if let Some(to) = choice.manager()
        && !can_receive(store, to).await?
    {
        return Err(BackendDispatchError::terminal(
            "agent_manager_manager_not_found",
        ));
    }
    let mut plan = Plan::default();
    let mut next = BTreeMap::new();
    for child in agents {
        if !store
            .agent_present(child)
            .await
            .map_err(|_| unavailable())?
        {
            return Err(BackendDispatchError::terminal(
                "agent_manager_agent_not_found",
            ));
        }
        let run = store
            .agent_spawn_receipt_by_agent_id(child)
            .await
            .map_err(|_| unavailable())?;
        // Only linked Runs are watched from launch. An unlinked Run has
        // no baseline from which to distinguish old outcomes on restart.
        let Some(run) =
            run.filter(|r| crate::run_links::LinkedParent::of(&r.plan.request).is_some())
        else {
            if !matches!(choice, AgentManagerChoiceV1::TopLevel) {
                plan.listing_only.push(child.clone());
            }
            continue;
        };
        let quiet = crate::child_result_policy::notify(state, &run.operation_id).await?
            == ChildResultNotifyV1::None;
        if let Some(client) = &run.plan.request.parent_client {
            if caller.is_some() {
                let mut error = BackendDispatchError::terminal("agent_manager_client_link");
                let mut details = json!({"workerId":child,"workerName":name(store,child).await?,"parentId":client.agent_id});
                if let Ok(now) = now_ms()
                    && let Ok(clients) = store.client_outbox_clients(now).await
                    && let Some(host) = clients.iter().find(|h| h.client_id == client.client_id)
                {
                    details["host"] = json!(host.label);
                }
                error.details = Some(details);
                return Err(error);
            }
            if quiet {
                if !matches!(choice, AgentManagerChoiceV1::TopLevel) {
                    plan.listing_only.push(child.clone());
                }
                continue;
            }
            // Only the linked computer can put a name to this ID.
            plan.retained.insert(child.clone(), client.agent_id.clone());
            plan.unchanged_results.push(child.clone());
            continue;
        }
        let start = starting(store, child).await?;
        let current = parents.moved(child).or(start.as_ref());
        if let Some(by) = caller {
            if current != Some(by) {
                let mut error = BackendDispatchError::terminal("agent_manager_not_parent");
                if let Some(parent) = current {
                    let parent_name = name(store, parent).await?;
                    let worker_name = name(store, child).await?;
                    error.message = format!(
                        "Only {parent_name} ({parent}) or the person in Work can move {worker_name} ({child})."
                    );
                    error.details = Some(
                        json!({"parentId":parent,"parentName":parent_name,"workerId":child,"workerName":worker_name}),
                    );
                }
                return Err(error);
            }
            if let Some(to) = choice.manager()
                && Some(to) != start.as_ref()
                && !entrusted(store, by, to).await?
            {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_target_unrelated",
                ));
            }
        }
        if matches!(choice, AgentManagerChoiceV1::RunParent)
            && let Some(parent) = &start
            && !can_receive(store, parent).await?
        {
            let mut error = BackendDispatchError::terminal("agent_manager_start_gone");
            if !quiet
                && let Some(parent) = current
                && can_receive(store, parent).await?
            {
                error.details = refusal_details(store, child, parent).await;
            }
            if error.details.is_none() {
                error.details =
                    Some(json!({"workerId":child,"workerName":name(store, child).await?}));
            }
            return Err(error);
        }
        if quiet {
            plan.quiet.push(child.clone());
        }
        // Report the same recipient we use for the move, also when its
        // notices are off and the choice names no agent (--run-parent).
        let recipient = match choice {
            AgentManagerChoiceV1::TopLevel if !quiet => current,
            AgentManagerChoiceV1::RunParent if quiet => start.as_ref(),
            AgentManagerChoiceV1::Agent(manager) if quiet => Some(manager),
            _ => None,
        };
        if let Some(parent) = recipient {
            if !plan.names.contains_key(parent) && can_receive(store, parent).await? {
                plan.names
                    .insert(parent.clone(), Some(name(store, parent).await?));
            }
            if plan.names.contains_key(parent) {
                plan.retained.insert(child.clone(), parent.clone());
            }
        }
        let target = match choice {
            AgentManagerChoiceV1::TopLevel => continue,
            AgentManagerChoiceV1::RunParent => start.as_ref(),
            AgentManagerChoiceV1::Agent(manager) => Some(manager),
        };
        if current == target {
            continue;
        }
        let parent = target.filter(|p| Some(*p) != start.as_ref()).cloned();
        next.insert(child.clone(), target.cloned());
        plan.moves.push(NoticeMove {
            child: child.clone(),
            previous: current.cloned(),
            expected_override: parents.moved(child).cloned(),
            destination: match target {
                Some(id) => name(store, id).await?,
                None => "The starting session".to_owned(),
            },
            run: run.operation_id,
            parent,
        });
    }
    for start in next.keys() {
        let mut seen = BTreeSet::from([start.clone()]);
        let mut above = next[start].clone();
        while let Some(id) = above {
            if !seen.insert(id.clone()) {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_manager_below",
                ));
            }
            if seen.len() > MAX_MANAGER_DEPTH {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_chain_too_long",
                ));
            }
            above = match next.get(&id) {
                Some(parent) => parent.clone(),
                None => match parents.moved(&id) {
                    Some(parent) => Some(parent.clone()),
                    None => starting(store, &id).await?,
                },
            };
        }
    }
    Ok(plan)
}
