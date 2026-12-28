//! Projects opt into the same review decision and inbox as a manual request.
//! The observer already has the revision. Only a manual call needs live().
use super::*;
use dure_app::DomainStore;
use dure_app_sqlite::pr_review::ProjectReader;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Setting {
    schema_version: u16,
    project_id: String,
    reader_id: Option<AgentIdV1>,
    backend: Option<String>,
    #[serde(default)]
    off: bool,
}

pub(super) async fn ended(state: &ServiceState, id: &AgentIdV1) -> Result<bool, String> {
    Ok(!state.store.review_agent_present(id).await.map_err(failed)?
        || crate::agent_runtime_projection::read_from(&state.store, id)
            .await
            .map_err(failed)?
            .is_stopped())
}

pub(super) async fn setting(state: &ServiceState, body: Value) -> Result<Value, String> {
    let invalid = "Give Dure a project and a reader, or use --off.";
    let req: Setting = serde_json::from_value(body).map_err(|_| invalid)?;
    let project = &req.project_id;
    if req.schema_version != 1
        || !crate::valid_project_id(project)
        || (req.off && req.reader_id.is_some())
        || req
            .backend
            .as_deref()
            .is_some_and(|id| !dure_backend_client::valid_profile_id(id))
    {
        return Err(invalid.into());
    }
    let registered = crate::projects_catalog_before_effects(state)
        .await
        .map_err(failed)?
        .project(project)
        .ok_or_else(|| format!("Dure doesn't know project {project}."))?;
    let store = &state.store;
    if let Some(id) = req.reader_id {
        if store.agent(&id).await.map_err(failed)?.is_none() {
            return Err(format!("Dure doesn't know agent {id}."));
        }
        let name = agent_name::called_now(store, &id)
            .await
            .map_err(failed)?
            .unwrap_or_else(|| id.to_string());
        if ended(state, &id).await? {
            return Err(format!("{name} has ended. Choose another reader."));
        }
        store
            .set_project_reader(
                project,
                Some(&ProjectReader {
                    id,
                    name,
                    backend: req.backend,
                }),
            )
            .await
            .map_err(failed)?;
    } else if req.off {
        store
            .set_project_reader(project, None)
            .await
            .map_err(failed)?;
    }
    let current = store.project_reader(project).await.map_err(failed)?;
    let (id, name, ended) = if let Some(reader) = current {
        let ended = ended(state, &reader.id).await?;
        let name = agent_name::called_now(store, &reader.id)
            .await
            .map_err(failed)?
            .unwrap_or(reader.name);
        (Some(reader.id), Some(name), ended)
    } else {
        (None, None, false)
    };
    let paths =
        tokio::task::spawn_blocking(move || dure_git_checkout::review_paths(registered.root()))
            .await
            .map_err(failed)?;
    Ok(
        json!({"schemaVersion":1,"projectId":project,"readerId":id,"reader":name,"ended":ended,"paths":paths}),
    )
}

pub(crate) async fn observed(
    state: &ServiceState,
    events: &[PullRequestEventV1],
    branches: &[(String, Vec<HeadPullRequest>)],
) {
    let mut openings: Vec<_> = events
        .iter()
        .filter(|e| e.kind == PullRequestEventKindV1::Opened)
        .collect();
    openings.sort_by_key(|e| (e.occurred_at_ms, e.pull_request.number));
    for opening in openings {
        if !state.is_mutation_authority() {
            break;
        }
        let pr = &opening.pull_request;
        if let Some(pull) = branches
            .iter()
            .filter(|(branch, _)| branch == &pr.head_branch)
            .flat_map(|(_, items)| items)
            .find(|p| p.url == pr.url && p.number == pr.number)
        {
            // A bad checkout or a temporarily unavailable Agent can't stop
            // the other openings. The next observation tries again.
            let _ = consider(state, &opening.event_id, pull).await;
        }
    }
}

async fn consider(
    state: &ServiceState,
    opening: &str,
    pull: &HeadPullRequest,
) -> Result<(), String> {
    let rev = open_head(pull)?;
    let store = &state.store;
    let head = &rev.head_ref_oid;
    store.retire_review(opening, head).await.map_err(failed)?;
    if rev.is_draft
        || pull
            .checks
            .as_ref()
            .is_some_and(|c| c.state != "SUCCESS" || &c.head_commit != head)
    {
        return Ok(());
    }
    let version = store.review_version(opening).await.map_err(failed)?;
    if store
        .review_at(opening, head)
        .await
        .map_err(failed)?
        .is_some()
    {
        return Ok(());
    }
    let event = store
        .review_opening(opening)
        .await
        .map_err(failed)?
        .ok_or(UNREAD)?;
    let receipt = opening_run(state, &event).await?;
    let project = receipt.plan.authority.project_id.as_str();
    let Some(reader) = store.project_reader(project).await.map_err(failed)? else {
        return Ok(());
    };
    if ended(state, &reader.id).await? {
        return Ok(());
    }
    let checkout = receipt
        .checkout_registration
        .map(|r| r.instance.canonical_path);
    if let Some(dir) = checkout.clone() {
        let (base, head) = (rev.base_ref_oid.clone(), head.clone());
        if !tokio::task::spawn_blocking(move || {
            dure_git_checkout::changes_owned_file(Path::new(&dir), &base, &head)
        })
        .await
        .unwrap_or(true)
        {
            return Ok(());
        }
    }
    let author = &event.subject.agent_id;
    if let Some(reason) = related(state, author, &reader.id, pull.number).await? {
        let mut q = Review::ask(
            &event,
            reader.id,
            head.clone(),
            rev.base_ref_name.clone(),
            crate::now_ms().map_err(failed)?,
        );
        q.details.project = Some(project.into());
        store.explain_review(&q, &reason).await.map_err(failed)?;
        state.pull_requests.review_changed.notify_one();
        return Ok(());
    }
    available(state, author, &reader.id).await?;
    decide(
        state,
        &event,
        &reader.id,
        rev,
        Observation {
            current: None,
            version,
            checkout,
            backend: reader.backend,
            project: Some(project.into()),
        },
        None,
    )
    .await?;
    Ok(())
}
