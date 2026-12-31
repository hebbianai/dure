//! The same SSH daemon and executable proof as Work's one-shot gateway.
//! Here the fixture acts as two desktops. Neither has a service or an account.
use super::*;
use dure_app::app_sign_in::{
    relay::{GrantV1, SnapshotV1, WRITE_CAPABILITY, WriteCheckV1},
    server::{FromDesktopV1 as FromDesktop, FromServerV1 as FromServer, OpenV1 as Open, SILENCE},
};
use dure_backend_client::{
    AppsStream, ProfileEndpoint, RuntimeConfig, SERVER_APPS,
    local_stream::LocalListener,
    pinned_keys_of, server_apps,
    test_support::{loopback_profile, remote_machine, sshd::Machine, write_owner_file},
};

// Keep both test desktops awake even when the other one is working or
// establishing its SSH connection. Sleep holds the socket open silently.
struct Desktop {
    task: tokio::task::JoinHandle<()>,
    frames: mpsc::Receiver<FromServer>,
    answers: mpsc::Sender<Option<FromDesktop>>,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Desktop {
    fn start(mut stream: AppsStream) -> Self {
        let (to_test, frames) = mpsc::channel(8);
        let (answers, mut from_test) = mpsc::channel(8);
        let task = tokio::spawn(async move {
            let mut bytes = Vec::new();
            loop {
                let frame = tokio::select! {
                    n=stream.output().read_until(b'\n',&mut bytes)=>{
                        if n.unwrap()==0{return}
                        let msg=serde_json::from_slice(&bytes).unwrap();
                        bytes.clear();
                        match msg {
                            FromServer::Ping(id)=>FromDesktop::Pong(id),
                            frame=>{to_test.send(frame).await.unwrap();continue;}
                        }
                    }
                    command=from_test.recv()=>match command {
                        Some(Some(answer))=>answer,
                        Some(None)=>return std::future::pending().await,
                        None=>return,
                    }
                };
                let mut line = serde_json::to_vec(&frame).unwrap();
                line.push(b'\n');
                stream.input().write_all(&line).await.unwrap();
            }
        });
        Self {
            task,
            frames,
            answers,
        }
    }

    async fn next(&mut self, phase: &str) -> FromServer {
        tokio::time::timeout(SILENCE, self.frames.recv())
            .await
            .expect(phase)
            .expect(phase)
    }
    async fn send(&self, frame: FromDesktop) {
        self.answers.send(Some(frame)).await.unwrap()
    }
}

async fn ask(state: &ServiceState, id: &str) -> Result<Value, BackendDispatchError> {
    let mut args = body();
    args["connectionId"] = json!(id);
    let req = test_request(
        state,
        apps::OPERATION,
        &[apps::CAPABILITY, SERVER_APPS],
        args,
    );
    let peer = Peer(exact_local_process_generation(std::process::id()).unwrap());
    apps::dispatch(state, Some(&peer), serde_json::from_value(req).unwrap()).await
}

const CUSTOM: &str = "dadadadadadadadadadadadadadadada";
const ARGUMENT: &str = "private-argument-marker";

async fn write_ticket(state: &Arc<ServiceState>, desktop: &mut Desktop, inspect: bool) -> u64 {
    let owner = state.clone();
    let call = tokio::spawn(async move {
        let args = json!({"schemaVersion":1,"session":body()["session"],"connectionId":CUSTOM,
            "tool":"add_comment","arguments":{"text":ARGUMENT}});
        let req = test_request(
            &owner,
            "apps.request_write",
            &[WRITE_CAPABILITY, SERVER_APPS],
            args,
        );
        let peer = Peer(exact_local_process_generation(std::process::id()).unwrap());
        apps::dispatch(&owner, Some(&peer), serde_json::from_value(req).unwrap()).await
    });
    let FromServer::Ask {
        id, caller, query, ..
    } = desktop.next("proposal").await
    else {
        panic!("proposal")
    };
    let Action::RequestWrite {
        caller: author,
        arguments,
        ..
    } = query.action
    else {
        panic!("write")
    };
    assert_eq!(author, *caller);
    assert_eq!(arguments["text"], ARGUMENT);
    let ticket = format!("{id:032x}");
    for phase in ["before showing", "after press", "before handoff"] {
        if inspect {
            desktop
                .send(FromDesktop::Check {
                    id: 3,
                    request: id,
                    check: WriteCheckV1::Current,
                })
                .await;
            assert!(matches!(
                desktop.next(phase).await,
                FromServer::Checked {
                    current: Some(true),
                    ..
                }
            ));
        }
        if phase == "before showing" {
            desktop
                .send(FromDesktop::Answer {
                    id,
                    answer: Answer::Pending(ticket.clone()),
                })
                .await;
            assert!(matches!(
                desktop.next("receipt").await,
                FromServer::Received { accepted: true, .. }
            ));
        }
    }
    assert_eq!(call.await.unwrap().unwrap()["pending"], ticket);
    id
}

async fn still_waiting(desktop: &mut Desktop, request: u64) {
    desktop
        .send(FromDesktop::Check {
            id: 77,
            request,
            check: WriteCheckV1::Current,
        })
        .await;
    assert!(matches!(
        desktop.next("other card").await,
        FromServer::Checked {
            id: 77,
            current: Some(true)
        }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_desktops_over_ssh_do_not_replace_each_other_or_the_local_one() {
    let (root, mut state) = super::super::kept_notice_tests::backend().await;
    let backend_root = crate::backend_runtime_root::ensure(root.path()).unwrap();
    state.canonical_descriptor_path = backend_root.durable().join("control-plane.json");
    crate::service_fixture::make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let (root, state, calls) = with_project(root, Arc::new(state)).await;
    // The ssh daemon is a child of this test, not of the fake terminal.
    state.phone_hub.secrets.test().parents = Some(Default::default());
    direct(&state).await;
    allow(&state);
    let agent = dure_app::AgentIdV1::new("reader").unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    report_worker(&state, &agent, &authority).await;
    let socket = &state.descriptor.socket_path;
    let listener = LocalListener::bind(socket).unwrap();
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).unwrap();
    let service = state.clone();
    let serve = tokio::spawn(async move {
        loop {
            let connection = listener.accept().await.unwrap();
            tokio::spawn(crate::handle_connection(service.clone(), connection));
        }
    });
    let computer = tempfile::tempdir_in("/tmp").unwrap();
    let lab = computer.path();
    fs::set_permissions(lab, fs::Permissions::from_mode(0o700)).unwrap();
    let program = lab.join("work");
    let script = format!(
        r#"#!/bin/sh
test "$1" = server-apps || exit 2
export DURE_TEST_APPS=1 DURE_TEST_ONCE_SOCKET_HEX="$3" DURE_TEST_ONCE_GENERATION="$5"
exec '{}' --exact workflow_tests::secret_tests::server::ssh::work_gateway_child --nocapture 2>&1 >>'{}/harness'
"#,
        std::env::current_exe().unwrap().display(),
        lab.display()
    );
    write_owner_file(&program, script.as_bytes(), true);
    let first = remote_machine(lab, program.to_str().unwrap(), false);
    let second = Machine::start(lab, "second", "ForceCommand false\n");
    let profile = |port| {
        let mut selected = loopback_profile(
            lab,
            port,
            &[&first.host_key, &second.host_key],
            ProfileEndpoint::UnixSocket {
                path: socket.clone(),
            },
        );
        let expected = &mut selected.profile.expected;
        expected.backend_id.clone_from(&state.descriptor.backend_id);
        expected.generation.clone_from(&state.descriptor.generation);
        selected
    };
    let mut selected = profile(first.port);
    let key = pinned_keys_of(&selected).unwrap().remove(0);
    let config = RuntimeConfig::default();
    let catalog = json!(Open::Catalog {});
    selected
        .profile
        .expected
        .capabilities
        .retain(|c| c != SERVER_APPS);
    assert!(
        server_apps(&selected, &config, &key, None, &catalog, || panic!(
            "older peer"
        ))
        .await
        .is_err()
    );
    let mut moved = profile(second.port);
    moved.profile.expected.capabilities.push(SERVER_APPS.into());
    assert!(
        server_apps(&moved, &config, &key, None, &catalog, || panic!(
            "another key"
        ))
        .await
        .is_err()
    );
    assert!(!second.logins().contains("Accepted"));
    selected
        .profile
        .expected
        .capabilities
        .push(SERVER_APPS.into());
    let mut replaced = selected.clone();
    replaced.profile.expected.generation = "f".repeat(32);
    assert!(
        server_apps(&replaced, &config, &key, None, &catalog, || true)
            .await
            .is_err()
    );
    let (_, rows) = server_apps(&selected, &config, &key, None, &catalog, || true)
        .await
        .unwrap();
    assert_eq!(rows["scopeId"], state.scope_id);
    assert_eq!(rows["projects"][0]["id"], "lookup-project");
    let projects = state
        .mail
        .read()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .projects
        .clone();
    let register = |id: &str, computer: &str| {
        json!(Open::Register {
            computer: computer.to_owned(),
            snapshot: SnapshotV1 {
                schema_version: 1,
                grants: vec![GrantV1 {
                    connection_id: ConnectionIdV1::parse(id).unwrap(),
                    account: "private-label-marker".into(),
                    service: Service::Mail,
                    projects: projects.clone(),
                }]
            }
        })
    };
    let birch = "11".repeat(16);
    let elm = "22".repeat(16);
    let mut grants = register(&birch, "Birch");
    grants["register"]["snapshot"]["grants"]
        .as_array_mut()
        .unwrap()
        .push(json!(GrantV1 {
            connection_id: ConnectionIdV1::parse(CUSTOM).unwrap(),
            account: "library.example".into(),
            service: Service::Custom,
            projects: projects.clone()
        }));
    let (one, _) = server_apps(
        &selected,
        &config,
        &key,
        Some(&state.scope_id),
        &grants,
        || true,
    )
    .await
    .unwrap();
    let mut one = Desktop::start(one);
    let (two, _) = server_apps(
        &selected,
        &config,
        &key,
        Some(&state.scope_id),
        &register(&elm, "Elm"),
        || true,
    )
    .await
    .unwrap();
    let mut two = Desktop::start(two);
    let mut old = body();
    old["connectionId"] = json!(birch);
    assert!(read(&state, old).await.is_err());
    let launch = |id: String| {
        let owner = Arc::clone(&state);
        tokio::spawn(async move { ask(&owner, &id).await })
    };
    let job = launch(birch.clone());
    let FromServer::Ask { id, query, .. } = one.next("read").await else {
        panic!("read")
    };
    assert!(matches!(query.action, Action::Read(_)));
    one.send(FromDesktop::Check {
        id: 1,
        request: id,
        check: WriteCheckV1::Current,
    })
    .await;
    assert!(matches!(
        one.next("live caller").await,
        FromServer::Checked {
            current: Some(true),
            ..
        }
    ));
    one.send(FromDesktop::Answer {
        id,
        answer: Answer::Messages(messages()),
    })
    .await;
    assert_eq!(job.await.unwrap().unwrap()["messages"], json!(messages()));
    assert!(matches!(
        one.next("read receipt").await,
        FromServer::Received { accepted: true, .. }
    ));
    let waiting = write_ticket(&state, &mut one, true).await;
    let slow = launch(birch.clone());
    let FromServer::Ask { id, .. } = one.next("slow read").await else {
        panic!("read")
    };
    one.send(FromDesktop::Answer {
        id,
        answer: Answer::Retry,
    })
    .await;
    assert!(matches!(
        one.next("read retry").await,
        FromServer::Received { accepted: true, .. }
    ));
    assert!(slow.await.unwrap().is_err());
    still_waiting(&mut one, waiting).await;
    let late = launch(birch.clone());
    let FromServer::Ask { id, .. } = one.next("late read").await else {
        panic!("read")
    };
    late.abort();
    assert!(late.await.is_err());
    one.send(FromDesktop::Check {
        id: 2,
        request: id,
        check: WriteCheckV1::Current,
    })
    .await;
    assert!(matches!(
        one.next("expired caller").await,
        FromServer::Checked {
            current: Some(false),
            ..
        }
    ));
    one.send(FromDesktop::Answer {
        id,
        answer: Answer::Unavailable,
    })
    .await;
    assert!(matches!(
        one.next("abandoned read").await,
        FromServer::Received {
            accepted: false,
            ..
        }
    ));
    still_waiting(&mut one, waiting).await;

    let slow = write_ticket(&state, &mut one, false).await;
    state.server_apps.1.store(true, Ordering::SeqCst);
    one.send(FromDesktop::Check {
        id: 78,
        request: slow,
        check: WriteCheckV1::Waiting,
    })
    .await;
    // The first check is still inspecting its session when this one returns.
    still_waiting(&mut one, waiting).await;
    assert!(matches!(
        one.next("unknown").await,
        FromServer::Checked {
            id: 78,
            current: None
        }
    ));
    one.send(FromDesktop::Finished(slow)).await;
    for _ in 0..65 {
        let done = write_ticket(&state, &mut one, false).await;
        one.send(FromDesktop::Finished(done)).await;
    }
    still_waiting(&mut one, waiting).await;

    // Removing access during a read does not label the computer offline.
    let revoked = launch(birch.clone());
    assert!(matches!(
        one.next("revocation").await,
        FromServer::Ask { .. }
    ));
    one.send(FromDesktop::Removed).await;
    assert!(revoked.await.unwrap().is_err());
    assert!(ask(&state, &birch).await.is_err());
    drop(one);
    let (one, _) = server_apps(
        &selected,
        &config,
        &key,
        Some(&state.scope_id),
        &grants,
        || true,
    )
    .await
    .unwrap();
    drop(one);
    let interrupted = launch(elm.clone());
    assert!(matches!(
        two.next("second computer").await,
        FromServer::Ask { .. }
    ));
    two.answers.send(None).await.unwrap();
    // A sleeping desktop can leave the SSH socket open.
    tokio::time::timeout(SILENCE + Duration::from_secs(2), interrupted)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(ask(&state, &birch).await.unwrap()["disconnected"], "Birch");
    assert_eq!(ask(&state, &elm).await.unwrap()["disconnected"], "Elm");
    drop(two);
    assert_eq!(read(&state, body()).await.unwrap()["account"], "Work");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for marker in [
        MAIL.as_bytes(),
        b"private-label-marker",
        ARGUMENT.as_bytes(),
    ] {
        super::super::secret_tests::check_files(root.path(), marker);
        super::super::secret_tests::check_files(lab, marker);
    }
    serve.abort();
}
