//! The desktop dials this computer's backend. One stream carries one grant
//! snapshot. A change drops that stream, including any answer still in flight.

use crate::dure_backend_transport::{alone::backend_program, app_root};
pub(super) use dure_app::app_sign_in::relay::Grant;
use dure_app::app_sign_in::relay::{Action, Answer, Query, Snapshot, Thread, CAPABILITY, REGISTER};
use dure_backend_client::{
    local_stream::LocalStream, parse_response, read_bounded_line, request_id, selected_profile,
    serialize_request_alone, verify_local_backend_peer, RuntimeConfig, SelectedProfile, WipedBytes,
    MAX_RESPONSE_BYTES,
};
use std::time::Duration;
use tauri::AppHandle;
use tokio::{
    io::{AsyncWriteExt, BufReader},
    sync::Notify,
    task::spawn_blocking,
    time::{sleep, timeout},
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

async fn run(app: &AppHandle) {
    let owner = app.clone();
    let grants = spawn_blocking(move || super::snapshot(&owner))
        .await
        .unwrap_or_default();
    if grants.is_empty() {
        // No socket and no periodic wake while no agent has access.
        return std::future::pending().await;
    }
    let Ok(body) = serde_json::to_value(Snapshot {
        schema_version: 1,
        grants,
    }) else {
        return std::future::pending().await;
    };
    let mut retry = Duration::from_secs(1);
    loop {
        if let Ok(Some((profile, stream))) = timeout(IO, register(&body)).await {
            retry = Duration::from_secs(1);
            let _ = serve(app, profile, stream).await;
        }
        sleep(retry).await;
        retry = (retry * 2).min(Duration::from_secs(60));
    }
}

fn local() -> Option<SelectedProfile> {
    selected_profile(&app_root().ok()?, &RuntimeConfig::default(), Some("local")).ok()
}

async fn register(body: &serde_json::Value) -> Option<(SelectedProfile, BufReader<LocalStream>)> {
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
    let program = backend_program()?;
    let id = request_id().ok()?;
    let request = serialize_request_alone(&selected, &id, REGISTER, body, &[CAPABILITY]).ok()?;
    let mut stream = LocalStream::connect(path).await.ok()?;
    verify_local_backend_peer(&stream).ok()?;
    let peer = program.prove(&stream, path)?;
    stream.write_all(&request.0).await.ok()?;
    let mut reader = BufReader::new(stream);
    let line = read_bounded_line(&mut reader).await.ok()?;
    let hello = parse_response(&line, &id, &selected, &[CAPABILITY]).ok()?;
    if hello.result["schemaVersion"] != 1 || program.prove(reader.get_ref(), path)? != peer {
        return None;
    }
    Some((selected, reader))
}

async fn serve(
    app: &AppHandle,
    profile: SelectedProfile,
    mut stream: BufReader<LocalStream>,
) -> Option<()> {
    let path = profile.profile.transport.local_address()?;
    let program = backend_program()?;
    let peer = program.prove(stream.get_ref(), path)?;
    loop {
        let line = WipedBytes(read_bounded_line(&mut stream).await.ok()?);
        if line.0.len() > 8193
            || program.prove(stream.get_ref(), path)? != peer
            || !profile.same_connection_identity(&local()?)
        {
            return None;
        }
        let query = serde_json::from_slice(&line.0).ok()?;
        let owner = app.clone();
        let reply = spawn_blocking(move || answer(&owner, query)).await.ok()?;
        if !profile.same_connection_identity(&local()?)
            || program.prove(stream.get_ref(), path)? != peer
        {
            return None;
        }
        let mut frame = WipedBytes::encode(&reply, MAX_RESPONSE_BYTES - 1).ok()?;
        frame.0.push(b'\n');
        timeout(IO, stream.get_mut().write_all(&frame.0))
            .await
            .ok()?
            .ok()?;
    }
}

fn answer(app: &AppHandle, query: Query) -> Answer {
    let id = &query.connection_id;
    let project = &query.project_id;
    match query.action {
        Action::Read(thread) => super::get_thread(app, id, project, &thread).map(Answer::Text),
        Action::Search(text) => super::search_threads(app, id, project, &text).map(|threads| {
            Answer::Threads(
                threads
                    .into_iter()
                    .map(|item| Thread {
                        id: item.id,
                        subject: item.subject,
                    })
                    .collect(),
            )
        }),
    }
    .unwrap_or(Answer::Unavailable)
}
