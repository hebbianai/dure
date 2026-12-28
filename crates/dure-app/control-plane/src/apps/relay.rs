//! A signed desktop offers a snapshot on a dedicated, authenticated local
//! stream. One query and one answer at a time. Closing, replacing a grant,
//! cancellation or an ambiguous response tears down this whole registration.

use super::{Connection, Connections, Job};
use crate::{BackendRequest, ServiceState, backend_request_response};
use dure_app::app_sign_in::relay::{Answer, CAPABILITY, Snapshot};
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

fn install(
    mail: &Connections,
    snapshot: Snapshot,
    desktop: mpsc::Sender<Job>,
) -> Option<Registered<'_>> {
    if snapshot.schema_version != 1 || !(1..=64).contains(&snapshot.grants.len()) {
        return None;
    }
    let mut next = BTreeMap::new();
    for grant in snapshot.grants {
        if grant.account.trim().is_empty()
            || grant.account.len() > 512
            || grant.account.contains(char::is_control)
            || grant.projects.is_empty()
        {
            return None;
        }
        let entry = Connection {
            account: grant.account,
            projects: grant.projects,
            desktop: desktop.clone(),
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

pub(crate) async fn register(
    state: &ServiceState,
    mut desktop: BufReader<LocalStream>,
    request: BackendRequest,
) -> Option<()> {
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|cap| cap == CAPABILITY)
        || !state.is_mutation_authority()
    {
        return None;
    }
    let signed = peer::desktop(desktop.get_ref())?;
    let snapshot = serde_json::from_value(request.body).ok()?;
    let (send, mut jobs) = mpsc::channel(1);
    let _registered = install(&state.mail, snapshot, send)?;
    let hello = backend_request_response(
        &state.descriptor,
        &request.request_id,
        Ok(json!({"schemaVersion":1})),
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
        let (query, mut reply) = tokio::select! {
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
        let answer = tokio::select! {
            _ = reply.closed() => return None,
            result = timeout(crate::REQUEST_DEADLINE, exchange(&mut desktop, &query)) => result.ok()??,
        };
        if peer::desktop(desktop.get_ref()).as_ref() != Some(&signed) {
            return None;
        }
        reply.send(answer).ok()?;
    }
}

async fn exchange(stream: &mut BufReader<LocalStream>, query: &super::Query) -> Option<Answer> {
    let mut frame = WipedBytes::encode(query, 8192).ok()?;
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
        ConnectionId,
        relay::{Action, Grant, Query},
    };

    fn id() -> ConnectionId {
        ConnectionId::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    fn grant() -> Grant {
        Grant {
            connection_id: id(),
            account: "Work".into(),
            projects: [ProjectIdV1::new("studio").unwrap()].into(),
        }
    }

    #[test]
    fn snapshots_are_exclusive_atomic_and_removed_with_the_stream() {
        let mail = Connections::default();
        let (tx, _rx) = mpsc::channel(1);
        let register = |grants| {
            install(
                &mail,
                Snapshot {
                    schema_version: 1,
                    grants,
                },
                tx.clone(),
            )
        };
        assert!(register(vec![grant(), grant()]).is_none());
        assert!(mail.read().unwrap().is_empty());
        let registered = register(vec![grant()]).unwrap();
        assert!(register(vec![grant()]).is_none());
        assert!(mail.read().unwrap().contains_key(&id()));
        drop(registered);
        assert!(mail.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_socket_carries_one_bounded_query_and_only_a_typed_reply() {
        let (backend, app) = LocalStream::pair().unwrap();
        assert!(peer::desktop(&backend).is_none());
        let mut reader = BufReader::new(backend);
        let query = Query {
            connection_id: id(),
            project_id: ProjectIdV1::new("studio").unwrap(),
            action: Action::Read("123".into()),
        };
        let fixture = tokio::spawn(async move {
            let mut caller = BufReader::new(app);
            for reply in [
                b"{\"text\":\"Untrusted mail\"}\n".as_slice(),
                b"{\"send\":true}\n",
            ] {
                let line = read_bounded_line(&mut caller).await.unwrap();
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&line).unwrap(),
                    json!({
                        "connectionId":id(), "projectId":"studio", "action":{"read":"123"}
                    })
                );
                caller.get_mut().write_all(reply).await.unwrap();
            }
        });
        assert!(
            matches!(exchange(&mut reader,&query).await,Some(Answer::Text(value)) if value == "Untrusted mail")
        );
        assert!(exchange(&mut reader, &query).await.is_none());
        fixture.await.unwrap();
    }
}
