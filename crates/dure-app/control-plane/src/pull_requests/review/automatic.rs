//! Projects opt into the same review decision and inbox as a manual request.
//! The observer already has the revision. Only a manual call needs live().
use super::*;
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
        supported(state, &id, &name).await?;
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
        // The choice stands even if this fails; the observer catches up.
        let _ = hand_over(state, project).await;
    } else if req.off {
        store
            .set_project_reader(project, None)
            .await
            .map_err(failed)?;
    }
    let current = store.project_reader(project).await.map_err(failed)?;
    let mut unavailable = None;
    let mut question = None;
    let (id, name, ended) = if let Some(reader) = current {
        let ended = ended(state, &reader.id).await?;
        let name = agent_name::called_now(store, &reader.id)
            .await
            .map_err(failed)?
            .unwrap_or(reader.name);
        if !ended {
            unavailable = can_answer(state, &reader.id, &name).await.err();
            question = store.reader_queue(&reader.id).await.map_err(failed)?.map(|(number, since, waiting)| {
                json!({"number": number, "sinceMs": since, "waiting": waiting})
            });
        }
        (Some(reader.id), Some(name), ended)
    } else {
        (None, None, false)
    };
    let paths =
        tokio::task::spawn_blocking(move || dure_git_checkout::review_paths(registered.root()))
            .await
            .map_err(failed)?;
    Ok(json!({
        "schemaVersion": 1, "projectId": project, "readerId": id, "reader": name,
        "ended": ended, "paths": paths, "unavailable": unavailable, "question": question,
    }))
}

/// What waits for an earlier reader goes to the one just chosen, without
/// asking GitHub. One that can't take it now gets it from the observer.
async fn hand_over(state: &ServiceState, project: &str) -> Result<(), String> {
    let store = &state.store;
    let Some(reader) = store.project_reader(project).await.map_err(failed)? else {
        return Ok(());
    };
    for old in store.waiting_reviews(i64::MAX).await.map_err(failed)? {
        if old.details.project.as_deref() != Some(project) || old.reader == reader.id {
            continue;
        }
        let version = store.review_version(&old.opening).await.map_err(failed)?;
        let Some(event) = store.review_opening(&old.opening).await.map_err(failed)? else {
            continue;
        };
        let author = &event.subject.agent_id;
        let number = event.pull_request.number;
        let mut q = Review::ask(
            &event,
            reader.id.clone(),
            old.head.clone(),
            old.details.base.clone(),
            crate::now_ms().map_err(failed)?,
        );
        q.details.project = Some(project.into());
        match related(state, author, &reader.id, number).await {
            Ok(Some(reason)) => explain(state, &q, &reason, Some(old.revision)).await?,
            Ok(None) if available(state, author, &reader.id).await.is_ok() => {
                q.details.files = old.details.files;
                q.details.more_files = old.details.more_files;
                q.details.backend = reader.backend.clone();
                // An answer or a push in between wins.
                store.save_review(&q, version, None).await.map_err(failed)?;
            }
            _ => {}
        }
    }
    state.pull_requests.review_changed.notify_one();
    Ok(())
}

async fn explain(
    state: &ServiceState,
    q: &Review,
    reason: &str,
    replaces: Option<i64>,
) -> Result<(), String> {
    state
        .store
        .explain_review(q, reason, replaces)
        .await
        .map_err(failed)?;
    state.pull_requests.review_changed.notify_one();
    Ok(())
}

/// Only the latest head of each watched opening is useful across polls.
/// A restart must see five minutes of empty rollups again.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    head: String,
    empty_since: Option<i64>,
    comparison: Option<Comparison>,
}

#[derive(Debug)]
struct Comparison {
    base: String,
    branch: String,
    files: Option<Vec<String>>,
}

impl Seen {
    fn ready(&mut self, pull: &HeadPullRequest, rev: &HeadRevision, now: i64) -> bool {
        if self.head != rev.head_ref_oid {
            *self = Self {
                head: rev.head_ref_oid.clone(),
                ..Self::default()
            };
        }
        if let Some(checks) = &pull.checks {
            self.empty_since = None;
            return checks.state == "SUCCESS" && checks.head_commit == self.head;
        }
        now.saturating_sub(*self.empty_since.get_or_insert(now)) >= 5 * 60 * 1000
    }

    fn comparison(&self, rev: &HeadRevision) -> Option<&Comparison> {
        self.comparison
            .as_ref()
            .filter(|c| c.base == rev.base_ref_oid && c.branch == rev.base_ref_name)
    }
}

pub(crate) async fn observed(
    state: &ServiceState,
    events: &[PullRequestEventV1],
    branches: &[(String, Vec<HeadPullRequest>)],
    heads: &mut BTreeMap<String, Seen>,
    now: i64,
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
            if pull.state != "OPEN" {
                heads.remove(&opening.event_id);
                continue;
            }
            if pull.revision.is_none() {
                continue;
            }
            // A bad checkout or a temporarily unavailable Agent can't stop
            // the other openings. The next observation tries again.
            let seen = heads.entry(opening.event_id.clone()).or_default();
            let _ = consider(state, &opening.event_id, pull, seen, now).await;
        }
    }
}

async fn consider(
    state: &ServiceState,
    opening: &str,
    pull: &HeadPullRequest,
    seen: &mut Seen,
    now: i64,
) -> Result<(), String> {
    let rev = open_head(pull)?;
    let store = &state.store;
    let head = &rev.head_ref_oid;
    store
        .retire_review(opening, head, None)
        .await
        .map_err(failed)?;
    if !seen.ready(pull, rev, now)
        || rev.is_draft
        || seen
            .comparison(rev)
            .is_some_and(|c| c.files.as_ref().is_some_and(Vec::is_empty))
    {
        return Ok(());
    }
    let version = store.review_version(opening).await.map_err(failed)?;
    // One question per commit, unless its reader can't answer it any more:
    // it was cancelled on the way, the reader ended before the answer, or
    // the person chose another one.
    let lost = store.review_at(opening, head).await.map_err(failed)?;
    if let Some(q) = &lost {
        let Some(project) = q
            .details
            .project
            .as_deref()
            .filter(|_| q.state == "waiting")
        else {
            return Ok(());
        };
        let chosen = store.project_reader(project).await.map_err(failed)?;
        if chosen.is_none_or(|chosen| chosen.id == q.reader)
            && q.delivery != "cancelled"
            && !ended(state, &q.reader).await?
        {
            return Ok(());
        }
    }
    let event = store
        .review_opening(opening)
        .await
        .map_err(failed)?
        .ok_or(UNREAD)?;
    let source = opening_source(state, &event).await?;
    let project = source.project.as_str();
    let Some(reader) = store.project_reader(project).await.map_err(failed)? else {
        return Ok(());
    };
    if ended(state, &reader.id).await? {
        return Ok(());
    }
    let checkout = source.checkout;
    if seen.comparison(rev).is_none() {
        let files = owned_files(state, checkout.as_deref(), rev).await;
        let unowned = files.as_ref().is_some_and(Vec::is_empty);
        seen.comparison = Some(Comparison {
            base: rev.base_ref_oid.clone(),
            branch: rev.base_ref_name.clone(),
            files,
        });
        if unowned {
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
        return explain(state, &q, &reason, lost.map(|q| q.revision)).await;
    }
    available(state, author, &reader.id).await?;
    decide(
        state,
        &event,
        &reader.id,
        rev,
        Observation {
            files: seen.comparison(rev).and_then(|c| c.files.clone()),
            current: lost.filter(|q| q.reader == reader.id),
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
