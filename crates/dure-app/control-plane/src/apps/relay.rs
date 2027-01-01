//! A signed desktop offers a snapshot on a dedicated, authenticated local
//! stream. One query and one answer at a time. Closing, replacing a grant,
//! or an ambiguous response tears down this whole registration.

use super::{Connection, Connections, Job, registered};
use crate::person_request::nothing_more;
use crate::project_catalog::ProjectCatalog;
use crate::{BackendRequest, ServiceState, backend_request_response};
use dure_app::app_sign_in::relay::{
    AnswerV1 as Answer, CAPABILITY, CUSTOM_CAPABILITY, ISSUES_CAPABILITY, MAX_CUSTOM_ACCOUNTS,
    MAX_ISSUE_ACCOUNTS, MAX_MAIL_ACCOUNTS, MAX_QUERY_BYTES, ServiceV1 as Service,
    SnapshotV1 as Snapshot, WITHDRAW_CAPABILITY, WRITE_CAPABILITY,
};
use dure_backend_client::{WipedBytes, local_stream::LocalStream, peer, read_bounded_line};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
    time::timeout,
};

struct Registered<'a>(&'a Connections);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        if let Ok(mut mail) = self.0.write() {
            mail.clear();
        }
    }
}

fn install<'a>(
    mail: &'a Connections,
    snapshot: Snapshot,
    desktop: mpsc::Sender<Job>,
    scope_id: &str,
    catalog: &ProjectCatalog,
    writer: Option<&peer::Program>,
    withdrawals: bool,
) -> Option<Registered<'a>> {
    let count = |service| {
        snapshot
            .grants
            .iter()
            .filter(|g| g.service == service)
            .count()
    };
    if snapshot.schema_version != 1
        || snapshot.grants.is_empty()
        || count(Service::Mail) > MAX_MAIL_ACCOUNTS
        || count(Service::Issues) > MAX_ISSUE_ACCOUNTS
        || count(Service::Custom) > MAX_CUSTOM_ACCOUNTS
    {
        return None;
    }
    let mut next = BTreeMap::new();
    for grant in snapshot.grants {
        if grant.account.trim().is_empty()
            || grant.account.len() > 512
            || grant.account.contains(char::is_control)
            || grant.projects.is_empty()
            || grant
                .projects
                .iter()
                .any(|project| registered(catalog, scope_id, &project.id).as_ref() != Some(project))
        {
            return None;
        }
        let entry = Connection {
            service: grant.service,
            account: grant.account,
            projects: grant.projects,
            desktop: desktop.clone(),
            withdrawals,
            writer: writer.filter(|_| grant.service == Service::Custom).cloned(),
        };
        if next.insert(grant.connection_id, Arc::new(entry)).is_some() {
            return None;
        }
    }
    let mut current = mail.write().ok()?;
    if !current.is_empty() {
        return None;
    }
    *current = next;
    Some(Registered(mail))
}

pub(crate) fn signed_desktop(
    stream: &LocalStream,
    opened: Option<&peer::Program>,
) -> Option<peer::Exact> {
    peer::desktop(stream).filter(|signed| opened.is_some_and(|opened| opened.runs_as(signed)))
}

pub(crate) async fn register(
    state: &ServiceState,
    mut desktop: BufReader<LocalStream>,
    opened: Option<&peer::Program>,
    request: BackendRequest,
) -> Option<()> {
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|cap| cap == CAPABILITY)
        || request.expected.scope_id.as_ref() != Some(&state.scope_id)
        || !state.is_mutation_authority()
    {
        return None;
    }
    // The app opened this connection itself.
    let signed = signed_desktop(desktop.get_ref(), opened)?;
    let snapshot: Snapshot = serde_json::from_value(request.body).ok()?;
    for grant in &snapshot.grants {
        let capability = match grant.service {
            Service::Mail => continue,
            Service::Issues => ISSUES_CAPABILITY,
            Service::Custom => CUSTOM_CAPABILITY,
        };
        if !request
            .expected
            .required_capabilities
            .iter()
            .any(|c| c == capability)
        {
            return None;
        }
    }
    let (send, mut jobs) = super::queue();
    let catalog = crate::projects_catalog_before_effects(state).await.ok()?;
    let required = &request.expected.required_capabilities;
    let writes = required.iter().any(|cap| cap == WRITE_CAPABILITY);
    let _registered = install(
        &state.mail,
        snapshot,
        send,
        &state.scope_id,
        &catalog,
        opened.filter(|_| writes),
        required.iter().any(|cap| cap == WITHDRAW_CAPABILITY),
    )?;
    let hello = backend_request_response(
        &state.descriptor,
        &request.request_id,
        Ok(json!({"schemaVersion":1,"writeUpdates":writes})),
    );
    let mut bytes = serde_json::to_vec(&hello).ok()?;
    bytes.push(b'\n');
    timeout(
        crate::REQUEST_IO_TIMEOUT,
        desktop.get_mut().write_all(&bytes),
    )
    .await
    .ok()?
    .ok()?;
    loop {
        let (query, reply) = tokio::select! {
            biased;
            _ = desktop.read_u8() => return None,
            job = jobs.recv() => job?,
        };
        if reply.is_closed() {
            continue;
        }
        if !state.is_mutation_authority()
            || peer::desktop(desktop.get_ref()).as_ref() != Some(&signed)
        {
            return None;
        }
        // A caller leaving after its query went out must not cancel the
        // others. Consume its one answer before starting the next request.
        let answer = timeout(crate::REQUEST_DEADLINE, exchange(&mut desktop, &query))
            .await
            .ok()??;
        // An app whose sign-in ended says so and leaves.
        if peer::desktop(desktop.get_ref()).as_ref() != Some(&signed)
            || !(matches!(answer, Answer::Unavailable | Answer::Reconnect)
                || nothing_more(&desktop))
        {
            return None;
        }
        let _ = reply.send(answer);
    }
}

async fn exchange(stream: &mut BufReader<LocalStream>, query: &super::Query) -> Option<Answer> {
    let mut frame = WipedBytes::encode(query, MAX_QUERY_BYTES).ok()?;
    frame.0.push(b'\n');
    stream.get_mut().write_all(&frame.0).await.ok()?;
    let bytes = WipedBytes(read_bounded_line(stream).await.ok()?);
    serde_json::from_slice(&bytes.0).ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use dure_app::ProjectIdV1;
    use dure_app::app_sign_in::{
        ConnectionIdV1,
        relay::{ActionV1 as Action, GrantV1 as Grant, ProjectV1 as Project, QueryV1 as Query},
    };

    fn id() -> ConnectionIdV1 {
        ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    fn grant(project: Project) -> Grant {
        Grant {
            service: Service::Mail,
            connection_id: id(),
            account: "Work".into(),
            projects: [project].into(),
        }
    }

    #[test]
    fn mail_round_trips_without_a_service_and_unknown_services_are_rejected() {
        let mut value = json!({"account":"Work", "connectionId":id(), "projects":[]});
        let mail = serde_json::from_value::<Grant>(value.clone()).unwrap();
        assert_eq!(mail.service, Service::Mail);
        assert_eq!(json!(mail), value);
        value["service"] = json!("issues");
        let tracker = serde_json::from_value::<Grant>(value.clone()).unwrap();
        assert_eq!(tracker.service, Service::Issues);
        assert_eq!(json!(tracker), value);
        value["service"] = json!("custom");
        assert_eq!(
            serde_json::from_value::<Grant>(value.clone())
                .unwrap()
                .service,
            Service::Custom
        );
        value["service"] = json!("unknown");
        assert!(serde_json::from_value::<Grant>(value).is_err());
    }

    #[test]
    fn snapshots_follow_the_registered_folder_and_durable_scope_not_the_profile_or_slug() {
        let home = crate::fixture_files::private_root();
        let other = crate::fixture_files::private_root();
        let scope = crate::backend_scope::load_or_create(home.path()).unwrap();
        let switched = crate::backend_scope::load_or_create(other.path()).unwrap();
        let register_root = |root: &std::path::Path| {
            let path = root.join("backend-projects.json");
            crate::project_catalog::register_project(
                &path,
                "studio".into(),
                "Studio".into(),
                dunce::canonicalize(root).unwrap().to_str().unwrap().into(),
            )
            .unwrap();
            crate::project_catalog::load_project_catalog(&path).unwrap()
        };
        let catalog = register_root(home.path());
        let project = registered(&catalog, &scope, &ProjectIdV1::new("studio").unwrap()).unwrap();
        let mail = Connections::default();
        let (tx, _rx) = mpsc::channel(1);
        let register = |scope_id: &str, catalog: &ProjectCatalog, grants| {
            install(
                &mail,
                Snapshot {
                    schema_version: 1,
                    grants,
                },
                tx.clone(),
                scope_id,
                catalog,
                None,
                false,
            )
        };
        let custom = |count| {
            (0..count)
                .map(|i| Grant {
                    service: Service::Custom,
                    connection_id: ConnectionIdV1::parse(&format!("{i:032x}")).unwrap(),
                    account: format!("docs-{i}.example"),
                    ..grant(project.clone())
                })
                .collect()
        };
        assert!(register(&scope, &catalog, custom(MAX_CUSTOM_ACCOUNTS + 1)).is_none());
        assert!(register(&scope, &catalog, custom(MAX_CUSTOM_ACCOUNTS)).is_some());
        let grants = || vec![grant(project.clone())];
        // A new local home may even point the same slug at the same directory.
        assert!(register(&switched, &catalog, grants()).is_none());
        let mut other_repository = project.clone();
        other_repository.repository_id = "another".into();
        assert!(register(&scope, &catalog, vec![grant(other_repository)]).is_none());
        assert!(
            register(
                &scope,
                &catalog,
                vec![grant(project.clone()), grant(project.clone())]
            )
            .is_none()
        );
        assert!(mail.read().unwrap().is_empty());
        let installed = register(&scope, &catalog, grants()).unwrap();
        assert!(register(&scope, &catalog, grants()).is_none());
        assert!(mail.read().unwrap().contains_key(&id()));
        drop(installed);
        assert!(mail.read().unwrap().is_empty());
        let replacement = register_root(other.path());
        assert!(register(&scope, &replacement, grants()).is_none());
    }

    #[tokio::test]
    async fn the_socket_carries_one_bounded_query_and_only_a_typed_reply() {
        let (backend, app) = LocalStream::pair().unwrap();
        assert!(peer::desktop(&backend).is_none());
        let mut reader = BufReader::new(backend);
        let query = Query {
            connection_id: id(),
            project: Project {
                id: ProjectIdV1::new("studio").unwrap(),
                scope_id: "first".into(),
                root_id: "folder".into(),
                repository_id: "repository".into(),
            },
            action: Action::Read("123".into()),
        };
        let fixture = tokio::spawn(async move {
            let mut caller = BufReader::new(app);
            for reply in [
                b"{\"messages\":[{\"sender\":\"From\",\"date\":\"Today\",\"text\":\"Untrusted mail\"}]}\n".as_slice(),
                b"{\"send\":true}\n",
            ] {
                let line = read_bounded_line(&mut caller).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&line).unwrap(),
                    json!({
                        "connectionId":id(), "project":{"id":"studio","scopeId":"first","rootId":"folder","repositoryId":"repository"}, "action":{"read":"123"}
                    })
                );
                caller.get_mut().write_all(reply).await.unwrap();
            }
        });
        assert!(
            matches!(exchange(&mut reader,&query).await,Some(Answer::Messages(value)) if value[0].text == "Untrusted mail" && value[0].sender == "From" && value[0].date == "Today")
        );
        assert!(exchange(&mut reader, &query).await.is_none());
        fixture.await.unwrap();
    }
}
