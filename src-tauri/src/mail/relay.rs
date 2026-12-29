//! The desktop dials this computer's backend. One stream carries one grant
//! snapshot. A change drops that stream, including any answer still in flight.

use crate::dure_backend_transport::{alone::backend_program, app_root};
pub(super) use dure_app::app_sign_in::relay::{
    AnswerV1 as Answer, GrantV1 as Grant, ProjectV1 as Project,
};
use dure_app::app_sign_in::relay::{
    QueryV1 as Query, ServiceV1 as Service, SnapshotV1 as Snapshot, CAPABILITY, CUSTOM_CAPABILITY,
    ISSUES_CAPABILITY, MAX_QUERY_BYTES, REGISTER,
};
use dure_backend_client::{
    exchange_alone, local_stream::LocalStream, parse_response, read_bounded_line, request_id,
    selected_profile, serialize_request_alone_in_scope, verify_local_backend_peer, RuntimeConfig,
    SelectedProfile, WipedBytes, MAX_RESPONSE_BYTES,
};
use serde_json::{json, Value};
use std::time::Duration;
use tauri::AppHandle;
use tokio::{
    io::{AsyncWriteExt, BufReader},
    sync::Notify,
    task::spawn_blocking,
    time::{sleep, timeout, Instant},
};

static CHANGED: Notify = Notify::const_new();
const IO: Duration = Duration::from_secs(5);

pub(super) fn supported() -> bool {
    use crate::keystore::{Class, Keystore};
    cfg!(target_os = "macos")
        && app_root()
            .ok()
            .and_then(|root| Keystore::for_app_root(&root).ok())
            .is_some_and(|store| store.class() == Class::OsBound)
}

pub(super) fn changed() {
    CHANGED.notify_one();
}

pub(super) fn start(app: AppHandle) {
    if !supported() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                biased;
                () = CHANGED.notified() => {},
                () = run(&app) => {},
            }
        }
    });
}

/// A locked store is not an empty set of grants. Retry without requiring
/// the person to edit a setting, and keep blocking reads off the executor.
async fn load_snapshot(
    load: impl Fn() -> Result<Vec<Grant>, &'static str> + Clone + Send + 'static,
) -> Vec<Grant> {
    let mut retry = Duration::from_secs(1);
    loop {
        if let Ok(Ok(grants)) = spawn_blocking(load.clone()).await {
            return grants;
        }
        sleep(retry).await;
        retry = (retry * 2).min(Duration::from_secs(60));
    }
}

async fn run(app: &AppHandle) {
    let mut retry = Duration::from_secs(1);
    loop {
        let owner = app.clone();
        let grants = load_snapshot(move || super::snapshot(&owner)).await;
        if grants.is_empty() {
            // No socket and no periodic wake while no agent has access.
            return std::future::pending().await;
        }
        if let Ok(Some((profile, stream, snapshot))) = timeout(IO, register(grants)).await {
            retry = Duration::from_secs(1);
            let _ = serve(app, profile, stream, snapshot).await;
        }
        sleep(retry).await;
        retry = (retry * 2).min(Duration::from_secs(60));
    }
}

fn local() -> Option<SelectedProfile> {
    selected_profile(&app_root().ok()?, &RuntimeConfig::default(), Some("local")).ok()
}

async fn read(
    selected: &SelectedProfile,
    operation: &str,
    capability: &str,
    scope_id: Option<&str>,
    body: Value,
) -> Option<Value> {
    let id = request_id().ok()?;
    let request =
        serialize_request_alone_in_scope(selected, &id, operation, &body, &[capability], scope_id)
            .ok()?;
    let answer = exchange_alone(
        &backend_program()?,
        selected,
        &request.0,
        Instant::now() + IO,
    )
    .await
    .ok()?;
    let reply = parse_response(&answer, &id, selected, &[capability]).ok()?;
    (reply.result["schemaVersion"] == 1).then_some(reply.result)
}

async fn catalog(selected: &SelectedProfile) -> Option<Vec<(Project, String)>> {
    let scope = read(
        selected,
        "backend.scope",
        "backend.scope.v1",
        None,
        json!({"schemaVersion":1}),
    )
    .await?;
    let scope_id = scope["scopeId"].as_str()?;
    let rows = read(
        selected,
        "projects.list",
        "projects.list",
        Some(scope_id),
        json!({"schemaVersion":1,"maxItems":128}),
    )
    .await?;
    if rows["complete"] != true || !selected.same_connection_identity(&local()?) {
        return None;
    }
    rows["projects"]
        .as_array()?
        .iter()
        .map(|row| {
            let project = Project {
                id: dure_app::ProjectIdV1::new(row["id"].as_str()?).ok()?,
                scope_id: scope_id.to_owned(),
                root_id: row["rootId"].as_str()?.to_owned(),
                repository_id: row["repositoryId"].as_str()?.to_owned(),
            };
            Some((project, row["displayName"].as_str()?.to_owned()))
        })
        .collect()
}

pub(super) async fn projects() -> Option<Vec<(Project, String)>> {
    catalog(&local()?).await
}

/// Never disclose even account labels to a local profile that replaced
/// the one the person chose. The backend repeats this check on receipt.
fn for_catalog(
    mut grants: Vec<Grant>,
    rows: &[(Project, String)],
    issues: bool,
    custom: bool,
) -> Option<Snapshot> {
    for grant in &mut grants {
        grant
            .projects
            .retain(|project| rows.iter().any(|(current, _)| current == project));
    }
    grants.retain(|grant| {
        !grant.projects.is_empty()
            && match grant.service {
                Service::Mail => true,
                Service::Issues => issues,
                Service::Custom => custom,
            }
    });
    (!grants.is_empty()).then_some(Snapshot {
        schema_version: 1,
        grants,
    })
}

async fn register(
    grants: Vec<Grant>,
) -> Option<(SelectedProfile, BufReader<LocalStream>, Snapshot)> {
    let selected = local()?;
    let path = selected.profile.transport.local_address()?;
    if !selected
        .profile
        .expected
        .capabilities
        .iter()
        .any(|cap| cap == CAPABILITY)
    {
        return None;
    }
    let rows = catalog(&selected).await?;
    let issues = selected
        .profile
        .expected
        .capabilities
        .iter()
        .any(|cap| cap == ISSUES_CAPABILITY);
    let custom = selected
        .profile
        .expected
        .capabilities
        .iter()
        .any(|cap| cap == CUSTOM_CAPABILITY);
    let snapshot = for_catalog(grants, &rows, issues, custom)?;
    let mut required = vec![CAPABILITY];
    for (service, capability) in [
        (Service::Issues, ISSUES_CAPABILITY),
        (Service::Custom, CUSTOM_CAPABILITY),
    ] {
        if snapshot.grants.iter().any(|g| g.service == service) {
            required.push(capability);
        }
    }
    let scope_id = &rows.first()?.0.scope_id;
    let program = backend_program()?;
    let id = request_id().ok()?;
    let body = serde_json::to_value(&snapshot).ok()?;
    let request = serialize_request_alone_in_scope(
        &selected,
        &id,
        REGISTER,
        &body,
        &required,
        Some(scope_id),
    )
    .ok()?;
    let mut stream = LocalStream::connect(path).await.ok()?;
    verify_local_backend_peer(&stream).ok()?;
    let peer = program.prove(&stream, path)?;
    stream.write_all(&request.0).await.ok()?;
    let mut reader = BufReader::new(stream);
    let line = read_bounded_line(&mut reader).await.ok()?;
    let hello = parse_response(&line, &id, &selected, &required).ok()?;
    if hello.result["schemaVersion"] != 1 || program.prove(reader.get_ref(), path)? != peer {
        return None;
    }
    Some((selected, reader, snapshot))
}

async fn serve(
    app: &AppHandle,
    profile: SelectedProfile,
    mut stream: BufReader<LocalStream>,
    snapshot: Snapshot,
) -> Option<()> {
    let path = profile.profile.transport.local_address()?;
    let program = backend_program()?;
    let peer = program.prove(stream.get_ref(), path)?;
    loop {
        let line = WipedBytes(read_bounded_line(&mut stream).await.ok()?);
        if line.0.len() > MAX_QUERY_BYTES + 1
            || program.prove(stream.get_ref(), path)? != peer
            || !profile.same_connection_identity(&local()?)
        {
            return None;
        }
        let query: Query = serde_json::from_slice(&line.0).ok()?;
        if !snapshot.grants.iter().any(|grant| {
            grant.connection_id == query.connection_id
                && grant.service == query.action.service()
                && grant.projects.contains(&query.project)
        }) {
            return None;
        }
        let owner = app.clone();
        let reply = spawn_blocking(move || super::read(&owner, query))
            .await
            .ok()?;
        if !profile.same_connection_identity(&local()?)
            || program.prove(stream.get_ref(), path)? != peer
        {
            return None;
        }
        send_reply(stream.get_mut(), reply).await?;
    }
}

// A sign-in that just ended changes the grants. Deliver the reason first,
// then leave serve so the next registration uses a fresh snapshot.
async fn send_reply(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    reply: Answer,
) -> Option<()> {
    let mut frame = WipedBytes::encode(&reply, MAX_RESPONSE_BYTES - 1).ok()?;
    frame.0.push(b'\n');
    timeout(IO, writer.write_all(&frame.0)).await.ok()?.ok()?;
    (!matches!(reply, Answer::Unavailable)).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::app_sign_in::ConnectionIdV1;

    fn chosen() -> Project {
        Project {
            id: dure_app::ProjectIdV1::new("studio").unwrap(),
            scope_id: "first".into(),
            root_id: "folder".into(),
            repository_id: "repository".into(),
        }
    }

    fn grants() -> Vec<Grant> {
        vec![Grant {
            service: Service::Mail,
            account: "Private".into(),
            address: None,
            connection_id: ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap(),
            projects: [chosen()].into(),
        }]
    }

    #[test]
    fn mail_only_backends_keep_mail_and_receive_no_tracker_labels() {
        let mixed = || {
            let mut rows = grants();
            rows.push(Grant {
                service: Service::Issues,
                account: "studio".into(),
                address: None,
                connection_id: ConnectionIdV1::parse("f123456789abcdef0123456789abcdef").unwrap(),
                projects: [chosen()].into(),
            });
            rows
        };
        let rows = [(chosen(), "Studio".into())];
        let mut all = mixed();
        let mut custom = grants().pop().unwrap();
        custom.service = Service::Custom;
        custom.address = Some("https://docs.example/mcp".into());
        all.push(custom);
        let older = for_catalog(all, &rows, true, false).unwrap();
        assert_eq!(older.grants.len(), 2);
        assert!(older.grants.iter().all(|g| g.service != Service::Custom));
        let old = for_catalog(mixed(), &rows, false, false).unwrap();
        assert_eq!(old.grants.len(), 1);
        assert!(old.grants[0].service.is_mail());
        assert!(serde_json::to_value(old).unwrap()["grants"][0]
            .get("service")
            .is_none());
        assert_eq!(
            for_catalog(mixed(), &rows, true, false)
                .unwrap()
                .grants
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn expiration_replies_before_withdrawing_the_snapshot() {
        let mut wire = Vec::new();
        assert!(send_reply(&mut wire, Answer::Unavailable).await.is_none());
        assert_eq!(wire, b"\"unavailable\"\n");
        wire.clear();
        assert!(send_reply(&mut wire, Answer::Retry).await.is_some());
        assert_eq!(wire, b"\"retry\"\n");
    }

    #[tokio::test]
    async fn a_temporarily_locked_store_recovers_without_an_edit_or_another_signal() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let reads = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&reads);
        let load = move || {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                Err("locked")
            } else {
                Ok(grants())
            }
        };
        let snapshot = timeout(Duration::from_secs(5), load_snapshot(load))
            .await
            .unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert_eq!(snapshot.len(), 1);
        assert!(snapshot[0].projects.contains(&chosen()));
        assert!(load_snapshot(|| Ok(Vec::new())).await.is_empty());
    }

    #[test]
    fn switching_the_local_profile_does_not_republish_a_grant_for_the_same_slug() {
        let chosen = chosen();
        let catalog = |project| [(project, "Studio".to_owned())];
        let other = Project {
            scope_id: "second".into(),
            ..chosen.clone()
        };
        assert!(for_catalog(grants(), &catalog(other), false, false).is_none());
        let moved = Project {
            root_id: "new".into(),
            ..chosen.clone()
        };
        assert!(for_catalog(grants(), &catalog(moved), false, false).is_none());
        assert!(for_catalog(grants(), &catalog(chosen.clone()), false, false).is_some());
    }
}
