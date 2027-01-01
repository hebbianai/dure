//! The desktop dials this computer's backend. One stream carries one grant
//! snapshot. A change drops that stream, including any answer still in flight.

use crate::dure_backend_transport::{alone::backend_program, app_root};
use dure_app::app_sign_in::relay::{
    ActionV1 as Action, QueryV1 as Query, ServiceV1 as Service, SnapshotV1 as Snapshot, CAPABILITY,
    CUSTOM_CAPABILITY, ISSUES_CAPABILITY, MAX_QUERY_BYTES, REGISTER, WITHDRAW_CAPABILITY,
    WRITE_CAPABILITY,
};
pub(super) use dure_app::app_sign_in::relay::{
    AnswerV1 as Answer, GrantV1 as Grant, ProjectV1 as Project, WriteCheckV1 as Check,
};
use dure_backend_client::{
    exchange_alone, local_stream::LocalStream, parse_response, read_bounded_line, request_id,
    selected_profile, serialize_request_alone_in_scope, verify_local_backend_peer, RuntimeConfig,
    SelectedProfile, WipedBytes, MAX_RESPONSE_BYTES,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Notify, Semaphore},
    task::spawn_blocking,
    time::{sleep, timeout, timeout_at, Instant},
};

static CHANGED: Notify = Notify::const_new();
const IO: Duration = Duration::from_secs(5);
// Well below the backend's 20-second relay deadline so a slow service returns
// retry without tearing down the stream for mail or the issue tracker.
pub(super) const READ_DEADLINE: Duration = Duration::from_secs(12);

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
        if let Ok(Some((profile, stream, snapshot, updates))) = timeout(IO, register(grants)).await
        {
            retry = Duration::from_secs(1);
            let _ = serve(app, profile, stream, snapshot, updates).await;
        }
        sleep(retry).await;
        retry = (retry * 2).min(Duration::from_secs(60));
    }
}

pub(super) fn local() -> Option<SelectedProfile> {
    let selected =
        selected_profile(&app_root().ok()?, &RuntimeConfig::default(), Some("local")).ok()?;
    selected.profile.transport.local_address()?;
    Some(selected)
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
) -> Option<(SelectedProfile, BufReader<LocalStream>, Snapshot, bool)> {
    let selected = local()?;
    let path = selected.profile.transport.local_address()?;
    let capabilities = &selected.profile.expected.capabilities;
    let supports = |cap: &str| capabilities.iter().any(|c| c == cap);
    if !supports(CAPABILITY) {
        return None;
    }
    let rows = catalog(&selected).await?;
    let snapshot = for_catalog(
        grants,
        &rows,
        supports(ISSUES_CAPABILITY),
        supports(CUSTOM_CAPABILITY),
    )?;
    let mut required = vec![CAPABILITY];
    for (service, capability) in [
        (Service::Issues, ISSUES_CAPABILITY),
        (Service::Custom, CUSTOM_CAPABILITY),
    ] {
        if snapshot.grants.iter().any(|g| g.service == service) {
            required.push(capability);
        }
    }
    if required.contains(&CUSTOM_CAPABILITY) && supports(WRITE_CAPABILITY) {
        required.push(WRITE_CAPABILITY);
        if supports(WITHDRAW_CAPABILITY) {
            required.push(WITHDRAW_CAPABILITY);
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
    Some((
        selected,
        reader,
        snapshot,
        hello.result["writeUpdates"] == true,
    ))
}

pub(super) async fn check_write(
    caller: &dure_app::app_sign_in::relay::WriteCallerV1,
    project: &Project,
    id: &dure_app::app_sign_in::ConnectionIdV1,
    check: Check,
) -> Option<bool> {
    let profile = local()?;
    let mut body =
        json!({"schemaVersion":1, "caller":caller, "project":project, "connectionId":id});
    if !matches!(check, Check::Current) {
        body["check"] = json!(check);
    }
    let result = read(
        &profile,
        dure_app::app_sign_in::relay::CHECK_WRITE,
        WRITE_CAPABILITY,
        Some(&project.scope_id),
        body,
    )
    .await?;
    if !profile.same_connection_identity(&local()?) {
        return None;
    }
    match check {
        Check::Waiting => result["ended"].as_bool().map(|ended| !ended),
        Check::Answered(_) | Check::Closed(_) => result["notified"].as_bool(),
        Check::Current => result["current"].as_bool(),
    }
}

async fn serve(
    app: &AppHandle,
    profile: SelectedProfile,
    mut stream: BufReader<LocalStream>,
    snapshot: Snapshot,
    updates: bool,
) -> Option<()> {
    let path = profile.profile.transport.local_address()?;
    let program = backend_program()?;
    let peer = program.prove(stream.get_ref(), path)?;
    let owner = app.clone();
    let registration = super::writes::register(app, updates).ok()?;
    let live = Arc::downgrade(&registration);
    serve_with(
        &mut stream,
        &snapshot,
        READ_DEADLINE,
        updates,
        |inner| {
            local().is_some_and(|current| profile.same_connection_identity(&current))
                && program.prove(inner, path).as_ref() == Some(&peer)
        },
        move |query, deadline, delivered| {
            super::read(&owner, query, deadline, &live, None, delivered)
        },
    )
    .await
}

// Older backends reject unknown answer variants and close the entire relay.
fn compatible(reply: Answer, asking: bool, updates: bool) -> Answer {
    match reply {
        Answer::Reconnect if !updates && asking => Answer::Unavailable,
        Answer::Reconnect if !updates => Answer::NoAccess,
        Answer::Refused(_) if !updates => Answer::Uncertain,
        other => other,
    }
}

async fn serve_with<S, V, R>(
    stream: &mut BufReader<S>,
    snapshot: &Snapshot,
    read_deadline: Duration,
    updates: bool,
    mut verify: V,
    reader: R,
) -> Option<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    V: FnMut(&S) -> bool,
    R: Fn(Query, std::time::Instant, tokio::sync::oneshot::Receiver<()>) -> Answer
        + Clone
        + Send
        + 'static,
{
    let mut in_flight: BTreeMap<dure_app::app_sign_in::ConnectionIdV1, Arc<Semaphore>> =
        BTreeMap::new();
    loop {
        let line = WipedBytes(read_bounded_line(stream).await.ok()?);
        if line.0.len() > MAX_QUERY_BYTES + 1 || !verify(stream.get_ref()) {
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
        let asking = matches!(query.action, Action::RequestWrite { .. });
        let deadline = Instant::now() + read_deadline;
        let slot = Arc::clone(
            in_flight
                .entry(query.connection_id.clone())
                .or_insert_with(|| Arc::new(Semaphore::new(1))),
        );
        // A read can time out while its blocking worker is still running.
        // Never let that worker start a write after the backend received Retry.
        let (delivered, receipt) = tokio::sync::oneshot::channel();
        let reply = match slot.try_acquire_owned() {
            Ok(_permit)
                if matches!(
                    query.action,
                    Action::FinishWrite { .. } | Action::WithdrawWrite { .. }
                ) =>
            {
                reader(query, deadline.into_std(), receipt)
            }
            Ok(permit) => {
                let run = reader.clone();
                let handle = spawn_blocking(move || {
                    let _permit = permit;
                    run(query, deadline.into_std(), receipt)
                });
                match timeout_at(deadline, handle).await {
                    Ok(Ok(answer)) => answer,
                    Ok(Err(_)) | Err(_) => Answer::Retry,
                }
            }
            Err(_) => Answer::Retry,
        };
        if !verify(stream.get_ref()) {
            return None;
        }
        let expired = matches!(reply, Answer::Reconnect);
        // A refusal downgraded to Uncertain on an older stream must not
        // count as delivery of the service's answer.
        let reply = compatible(reply, asking, updates);
        let confirm = confirms(asking, &reply);
        send_reply(stream.get_mut(), reply).await?;
        if confirm {
            let _ = delivered.send(());
        }
        if expired {
            return None;
        }
    }
}

pub(super) fn confirms(asking: bool, reply: &Answer) -> bool {
    (asking && matches!(reply, Answer::Pending(_)))
        || matches!(reply, Answer::ToolResult(_) | Answer::Refused(_))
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
            connection_id: ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap(),
            projects: [chosen()].into(),
        }]
    }

    #[test]
    fn only_a_backend_that_offers_updates_receives_the_new_answers() {
        let refused = || {
            Answer::Refused(dure_app::app_sign_in::relay::CustomToolResultV1 {
                text: "invalid".into(),
            })
        };
        assert!(matches!(
            compatible(refused(), false, false),
            Answer::Uncertain
        ));
        assert!(matches!(
            compatible(refused(), false, true),
            Answer::Refused(_)
        ));
        assert!(matches!(
            compatible(Answer::Reconnect, true, false),
            Answer::Unavailable
        ));
        assert!(matches!(
            compatible(Answer::Reconnect, false, false),
            Answer::NoAccess
        ));
    }

    #[test]
    fn mail_only_backends_keep_mail_and_receive_no_tracker_labels() {
        let mixed = || {
            let mut rows = grants();
            rows.push(Grant {
                service: Service::Issues,
                account: "studio".into(),
                connection_id: ConnectionIdV1::parse("f123456789abcdef0123456789abcdef").unwrap(),
                projects: [chosen()].into(),
            });
            rows
        };
        let rows = [(chosen(), "Studio".into())];
        let mut all = mixed();
        let mut custom = grants().pop().unwrap();
        custom.service = Service::Custom;
        custom.account = "docs.example".into();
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

    #[tokio::test]
    async fn only_delivered_tickets_and_service_results_can_continue_automatically() {
        for (asking, updates, lose_stream) in [
            (true, true, false),
            (true, true, true),
            (false, true, false),
            (false, true, true),
            (false, false, false),
        ] {
            let mut grants = grants();
            grants[0].service = Service::Custom;
            let caller = dure_app::app_sign_in::relay::WriteCallerV1 {
                agent: dure_app::AgentIdV1::new("writer").unwrap(),
                session: dure_app::AgentSpawnParentV1 {
                    session_id: "session".into(),
                    workspace_id: "work".into(),
                },
                pid: 123,
                start_marker: "start".into(),
            };
            let query = Query {
                project: chosen(),
                connection_id: grants[0].connection_id.clone(),
                action: if asking {
                    Action::RequestWrite {
                        caller,
                        tool: "send".into(),
                        arguments: json!({}),
                    }
                } else {
                    Action::FinishWrite {
                        caller,
                        ticket: "a".repeat(32),
                    }
                },
            };
            let snapshot = Snapshot {
                schema_version: 1,
                grants,
            };
            let (report, mut receipts) = tokio::sync::mpsc::unbounded_channel();
            let (desktop, mut backend) = tokio::io::duplex(4096);
            backend
                .write_all(format!("{}\n", serde_json::to_string(&query).unwrap()).as_bytes())
                .await
                .unwrap();
            backend.shutdown().await.unwrap();
            if lose_stream {
                drop(backend);
            }
            serve_with(
                &mut BufReader::new(desktop),
                &snapshot,
                IO,
                updates,
                |_| true,
                move |_, _, receipt| {
                    report.send(receipt).unwrap();
                    if asking {
                        Answer::Pending("a".repeat(32))
                    } else {
                        Answer::Refused(dure_app::app_sign_in::relay::CustomToolResultV1 {
                            text: "invalid".into(),
                        })
                    }
                },
            )
            .await;
            assert_eq!(
                receipts.recv().await.unwrap().await.is_err(),
                lose_stream || !updates
            );
        }
    }

    #[tokio::test]
    async fn a_hung_service_returns_retry_and_keeps_mail_and_tracker_answering_on_the_same_stream()
    {
        use dure_app::app_sign_in::relay::{IssueV1 as Issue, MessageV1 as Message};
        let project = chosen();
        let mail_id = ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap();
        let issues_id = ConnectionIdV1::parse("f123456789abcdef0123456789abcdef").unwrap();
        let custom_id = ConnectionIdV1::parse("c123456789abcdef0123456789abcdef").unwrap();
        let snapshot = Snapshot {
            schema_version: 1,
            grants: vec![
                Grant {
                    service: Service::Mail,
                    account: "Private".into(),
                    connection_id: mail_id.clone(),
                    projects: [project.clone()].into(),
                },
                Grant {
                    service: Service::Issues,
                    account: "studio".into(),
                    connection_id: issues_id.clone(),
                    projects: [project.clone()].into(),
                },
                Grant {
                    service: Service::Custom,
                    account: "slow.example".into(),
                    connection_id: custom_id.clone(),
                    projects: [project.clone()].into(),
                },
            ],
        };
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let gate = Arc::new(std::sync::Mutex::new(release_rx));
        let custom_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let custom_calls_reader = Arc::clone(&custom_calls);
        let (desktop_end, backend_end) = tokio::io::duplex(16 * 1024);
        let server = tokio::spawn(async move {
            let mut stream = BufReader::new(desktop_end);
            serve_with(
                &mut stream,
                &snapshot,
                Duration::from_millis(250),
                true,
                |_| true,
                move |query, _, _| match query.action {
                    Action::ListTools
                    | Action::CallTool { .. }
                    | Action::ListWrites
                    | Action::RequestWrite { .. }
                    | Action::WithdrawWrite { .. }
                    | Action::FinishWrite { .. } => {
                        custom_calls_reader.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let _ = gate.lock().unwrap().recv();
                        Answer::Tools(Vec::new())
                    }
                    Action::Read(_) | Action::Search(_) => Answer::Messages(vec![Message {
                        sender: "Alice".into(),
                        date: "Today".into(),
                        text: "Mail still works".into(),
                    }]),
                    Action::GetIssue(_) | Action::SearchIssues(_) => Answer::Issues(vec![Issue {
                        id: "ENG-1".into(),
                        title: "Tracker still works".into(),
                        author: "Bob".into(),
                        date: "2026-12-29T00:00:00Z".into(),
                        text: "Body".into(),
                    }]),
                },
            )
            .await;
        });
        async fn ask(backend: &mut BufReader<tokio::io::DuplexStream>, query: Query) -> Answer {
            let line = format!("{}\n", serde_json::to_string(&query).unwrap());
            backend.get_mut().write_all(line.as_bytes()).await.unwrap();
            let reply = read_bounded_line(backend).await.unwrap();
            serde_json::from_slice::<Answer>(&reply).unwrap()
        }
        let mut backend = BufReader::new(backend_end);
        // 1. Slow custom service hits the read deadline and replies Retry without closing the stream.
        let first = ask(
            &mut backend,
            Query {
                connection_id: custom_id.clone(),
                project: project.clone(),
                action: Action::ListTools,
            },
        )
        .await;
        assert!(matches!(first, Answer::Retry));
        assert_eq!(custom_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // 2. Mail still answers right behind it on the same live stream.
        let mail = ask(
            &mut backend,
            Query {
                connection_id: mail_id.clone(),
                project: project.clone(),
                action: Action::Read("abc".into()),
            },
        )
        .await;
        assert!(matches!(mail, Answer::Messages(rows) if rows[0].text == "Mail still works"));
        // 3. Issue tracker also answers right behind it on the same live stream.
        let issues = ask(
            &mut backend,
            Query {
                connection_id: issues_id,
                project: project.clone(),
                action: Action::GetIssue("ENG-1".into()),
            },
        )
        .await;
        assert!(matches!(issues, Answer::Issues(rows) if rows[0].title == "Tracker still works"));
        // 4. A second call to the still-hung custom service returns Retry immediately
        //    (without waiting another read_deadline or spawning a second call) and keeps mail fast.
        let retry_started = Instant::now();
        let second = ask(
            &mut backend,
            Query {
                connection_id: custom_id,
                project: project.clone(),
                action: Action::ListTools,
            },
        )
        .await;
        assert!(matches!(second, Answer::Retry));
        assert!(
            retry_started.elapsed() < Duration::from_millis(100),
            "taken slot should reply Retry immediately, waited {:?}",
            retry_started.elapsed()
        );
        assert_eq!(custom_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let mail_again = ask(
            &mut backend,
            Query {
                connection_id: mail_id,
                project,
                action: Action::Read("def".into()),
            },
        )
        .await;
        assert!(matches!(mail_again, Answer::Messages(_)));
        drop(backend);
        let _ = release_tx.send(());
        server.await.unwrap();
    }
}
