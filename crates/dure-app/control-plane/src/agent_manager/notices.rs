//! A listing can differ from delivery (old clients and top level). Check
//! both graphs under the move lock, using only evidence this backend kept.
use super::*;
use dure_app::{AgentSpawnJournalStore, ChildResultNotifyV1};

pub(super) async fn caller(
    state: &ServiceState,
    claim: Option<&CallerAgentClaimV1>,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    let Some(claim) = claim else { return Ok(None) };
    if !claim.is_valid() {
        return Err(request_invalid());
    }
    if let Some(session) = &claim.session {
        let bound = crate::agent_spawn_parent_claim::caller_session_agent(state, session).await?;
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

#[derive(Default)]
pub(super) struct Plan {
    pub moves: Vec<NoticeMove>,
    pub quiet: Vec<AgentIdV1>,
    pub retained: BTreeMap<AgentIdV1, AgentIdV1>,
    pub names: BTreeMap<AgentIdV1, Option<String>>,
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
        && !store.agent_present(to).await.map_err(|_| unavailable())?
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
        if run
            .as_ref()
            .is_some_and(|r| r.plan.request.parent_client.is_some())
        {
            return Err(BackendDispatchError::terminal("agent_manager_client_link"));
        }
        let start = starting(store, child).await?;
        let current = parents.moved(child).or(start.as_ref());
        if let Some(by) = caller {
            if current != Some(by) {
                return Err(BackendDispatchError::terminal("agent_manager_not_parent"));
            }
            if let Some(target) = choice.manager()
                && Some(target) != start.as_ref()
                && starting(store, target).await?.as_ref() != Some(by)
                && !store
                    .handed_to(by, target)
                    .await
                    .map_err(|_| unavailable())?
            {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_target_unrelated",
                ));
            }
        }
        let Some(run) = run else { continue };
        if crate::run_links::LinkedParent::of(&run.plan.request).is_none() {
            if choice.manager().is_some() {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_no_run_parent",
                ));
            }
            continue;
        }
        if crate::child_result_policy::notify(state, &run.operation_id).await?
            == ChildResultNotifyV1::None
        {
            plan.quiet.push(child.clone());
        } else if matches!(choice, AgentManagerChoiceV1::TopLevel)
            && let Some(parent) = current
        {
            // The listing is about to lose its manager. Report the recipient
            // from this same snapshot, including any earlier transfer.
            if !plan.names.contains_key(parent)
                && store
                    .agent_present(parent)
                    .await
                    .map_err(|_| unavailable())?
            {
                let name = match agent_name::called_now(store, parent).await? {
                    Some(name) => Some(name),
                    None => store
                        .agent(parent)
                        .await
                        .map_err(|_| unavailable())?
                        .map(|a| a.display_name),
                };
                plan.names.insert(parent.clone(), name);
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
