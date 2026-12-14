//! #1799 end to end over real SSH: an agent on a remote backend leaves a
//! message for an agent on the computer that uses that backend. The
//! computer's backend reads it through its backend profile, puts it in its
//! agent's inbox, and settles it on the remote.
//!
//! Two backends of this build serve two disposable homes, started as the CLI
//! starts them. A private `sshd` on loopback plays the remote machine: the
//! profile asks for `~/.local/bin/dure-control-plane gateway`, and its
//! `ForceCommand` runs this build's `gateway` with the same arguments, so
//! nothing reads the account's own home. The computer's backend runs the
//! system's `ssh` with the profile's own known-hosts file and key.

use super::*;

use dure_app::AgentRuntimeTransitionStore as _;

/// The agent on the remote that sends, and the one here that receives.
const SENDER: &str = "agent-remote-1";
const RECIPIENT: &str = "agent-here-1";
/// The managed Session `write_session_query_fixture` shows, which the
/// recipient runs in, with the generation that fixture reports.
const SESSION: &str = "session-remote-1";
const WORKSPACE: &str = "workspace-remote-1";
const PROFILE: &str = "build-box";
/// Send to inbox, at the 95th percentile (#1799 plan).
const PROMPT: Duration = Duration::from_secs(3);

fn sshd_executable() -> PathBuf {
    [
        "/usr/sbin/sshd",
        "/usr/local/sbin/sshd",
        "/usr/lib/ssh/sshd",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
    .expect("no sshd; install openssh-server")
}

fn keygen(path: &Path) {
    let status = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "client-link-lab",
            "-f",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

fn current_user() -> String {
    let output = Command::new("id").arg("-un").output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// The remote machine: a private `sshd` with its own host key, which lets in
/// the lab's client key and runs only this build's gateway.
struct Machine {
    port: u16,
    /// `<type> <base64>`, as a known-hosts line names it.
    host_key: String,
    log: PathBuf,
    /// The only handle that stops it: never a pattern kill.
    server: Child,
}

impl Machine {
    fn start(lab: &Path) -> Self {
        let host_key = lab.join("host_key");
        keygen(&host_key);
        keygen(&lab.join("client_key"));
        fs::copy(lab.join("client_key.pub"), lab.join("authorized_keys")).unwrap();
        let gateway = lab.join("gateway");
        write_fixture_executable(
            &gateway,
            format!(
                "#!/bin/sh\nset -f\nset -- $SSH_ORIGINAL_COMMAND\nshift\nexec '{}' \"$@\"\n",
                env!("CARGO_BIN_EXE_dure-control-plane")
            )
            .as_bytes(),
        );
        let config = lab.join("sshd_config");
        let log = lab.join("sshd.log");
        fs::write(
            &config,
            format!(
                "ListenAddress 127.0.0.1\n\
                 HostKey {host_key}\n\
                 AuthorizedKeysFile {authorized_keys}\n\
                 PasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\n\
                 UsePAM no\n\
                 PubkeyAuthentication yes\n\
                 StrictModes no\n\
                 ForceCommand {gateway}\n\
                 LogLevel VERBOSE\n",
                host_key = host_key.display(),
                authorized_keys = lab.join("authorized_keys").display(),
                gateway = gateway.display(),
            ),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let pid_file = lab.join(format!("sshd-{port}.pid"));
            let mut server = Command::new(sshd_executable())
                .arg("-D")
                .arg("-f")
                .arg(&config)
                .args(["-p", &port.to_string()])
                .arg("-o")
                .arg(format!("PidFile={}", pid_file.display()))
                .arg("-E")
                .arg(&log)
                .spawn()
                .unwrap();
            loop {
                let exited = server.try_wait().unwrap().is_some();
                let published = fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|pid| pid.trim().parse::<u32>().ok());
                if published == Some(server.id())
                    && std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
                {
                    let key = fs::read_to_string(host_key.with_extension("pub")).unwrap();
                    let mut words = key.split_whitespace();
                    let host_key = format!("{} {}", words.next().unwrap(), words.next().unwrap());
                    return Self {
                        port,
                        host_key,
                        log,
                        server,
                    };
                }
                if exited || Instant::now() >= deadline {
                    let _ = server.kill();
                    let _ = server.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(
                Instant::now() < deadline,
                "sshd did not start: {}",
                fs::read_to_string(&log).unwrap_or_default()
            );
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        if thread::panicking() {
            eprintln!(
                "sshd said:\n{}",
                fs::read_to_string(&self.log).unwrap_or_default()
            );
        }
    }
}

/// A backend of this build on a home of its own, started as the CLI starts it.
fn backend_home(lab: &Path, name: &str, hmux: impl FnOnce(&Path) -> PathBuf) -> (PathBuf, PathBuf) {
    let root = lab.join(name);
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let hmux = hmux(&root);
    let started = output_with_recovery(&mut cli_command(
        &root,
        &hmux,
        &["profiles", "list", "--json"],
    ));
    assert!(
        started.status.success(),
        "{name}: stdout={} stderr={}",
        String::from_utf8_lossy(&started.stdout),
        String::from_utf8_lossy(&started.stderr)
    );
    (root, hmux)
}

/// What `operation` answers, or the refusal's code.
fn ask(root: &Path, operation: &str, capabilities: &[&str], body: Value) -> Result<Value, String> {
    let response = backend_request(root, &read_descriptor(root), operation, capabilities, body);
    match response.get("result") {
        Some(result) if !result.is_null() => Ok(result.clone()),
        _ => Err(response["error"]["code"]
            .as_str()
            .map_or_else(|| response.to_string(), str::to_owned)),
    }
}

fn seed_agent(runtime: &tokio::runtime::Runtime, root: &Path, agent: &str, workspace: &str) {
    let database = root.join("backend/application-state.sqlite3");
    runtime.block_on(async {
        let store = SqliteDomainStore::open(&database).await.unwrap();
        let project_id = ProjectIdV1::new("project-lab").unwrap();
        let workspace_id = WorkspaceIdV1::new(workspace).unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                root_path: repository_root().to_string_lossy().into_owned(),
                display_name: "Lab".into(),
                created_at_ms: 10,
                updated_at_ms: 10,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: repository_root().to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 20,
                updated_at_ms: 20,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: AgentIdV1::new(agent).unwrap(),
                workspace_id,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                display_name: format!("{agent} display"),
                created_at_ms: 30,
                updated_at_ms: 30,
            })
            .await
            .unwrap();
        store.close().await;
    });
}

/// The recipient: an Agent this computer's backend runs in a terminal, in
/// the managed Session the Hmux fixture shows, with a Run on that Session so
/// that its inbox takes Messages.
fn seed_recipient(runtime: &tokio::runtime::Runtime, root: &Path) {
    seed_agent(runtime, root, RECIPIENT, WORKSPACE);
    let stop_fence = json!({
        "runnerPrincipal": "remote-runner",
        "runnerInstance": "remote-runner-1",
        "channelEpoch": "4",
        "hostInstanceId": "remote-host-1",
        "terminalEpoch": "remote-terminal-1"
    });
    ask(
        root,
        "agent_checkpoint.binding.ensure",
        &["agent_checkpoint.binding.ensure"],
        json!({
            "schemaVersion": 1,
            "agentId": RECIPIENT,
            "sessionId": SESSION,
            "workspaceId": WORKSPACE,
            "displayName": "Recipient",
            "worktreePath": repository_root(),
            "stopFence": stop_fence,
        }),
    )
    .unwrap();
    let database = root.join("backend/application-state.sqlite3");
    runtime.block_on(async {
        let store = SqliteDomainStore::open(&database).await.unwrap();
        let agent = AgentIdV1::new(RECIPIENT).unwrap();
        let authority = store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        store
            .converge_agent_checkpoint_provider_conversation(&authority, "recipient-conversation")
            .await
            .unwrap();
        store
            .initialize_agent_runtime_selection(&dure_app::AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent,
                provider_id: ProviderIdV1::new("codex").unwrap(),
                interaction_profile: dure_app::AgentInteractionProfileV1::NativeCli,
                execution_profile: dure_app::AgentExecutionProfileV1::ProviderDefault,
                permission_mode: dure_app::ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 1,
                selected_by_operation_id: None,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store.close().await;
    });
    let mut session = stop_fence;
    session["sessionId"] = json!(SESSION);
    session["workspaceId"] = json!(WORKSPACE);
    session["providerId"] = json!("codex");
    ask(
        root,
        "orchestration.invoke",
        &["orchestration.invoke"],
        json!({
            "apiVersion": "dure.orchestration/v1",
            "method": "run.create",
            "body": {
                "schemaVersion": 1,
                "workflowKindRef": "workflow.existing-session-reporting",
                "task": {
                    "summary": "Take messages",
                    "instructions": "Read the inbox."
                },
                "session": session,
                "integrationReceipt": {
                    "installRootRef": "install-codex-fixture",
                    "version": "fixture-v1",
                    "digest": "a".repeat(64),
                    "channel": "test",
                    "capabilities": [
                        "event_cursor_v1",
                        "idempotent_delivery_receipt_v1",
                        "interaction_message_v1",
                        "interaction_decision_v1",
                        "mcp_stdio_v1"
                    ]
                },
                "runtimeRef": "runtime.hmux",
                "targetReference": "orchestration.current-session",
                "idempotencyKey": "client-link-lab-run",
                "createdAtMs": 1_050
            }
        }),
    )
    .unwrap();
}

/// Adds profile `build-box`, which reaches the remote through `machine`, to
/// the computer's catalog, as `dure profiles add` writes one for a backend
/// that advertises `outbox` (`client_outbox.v1`, which an older one lacks).
fn add_profile(computer: &Path, lab: &Path, machine: &Machine, remote: &Descriptor, outbox: bool) {
    let known_hosts = computer.join("build-box.known_hosts");
    fs::write(
        &known_hosts,
        format!("[127.0.0.1]:{} {}\n", machine.port, machine.host_key),
    )
    .unwrap();
    let identity = computer.join("build-box.key");
    fs::copy(lab.join("client_key"), &identity).unwrap();
    for file in [&known_hosts, &identity] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let capabilities: Vec<&str> = [
        "backend.connection.persistent",
        "backend.transport.ssh_gateway",
    ]
    .into_iter()
    .chain(outbox.then_some("client_outbox.v1"))
    .collect();
    let catalog_path = computer.join("backend-profiles.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&catalog_path).unwrap()).unwrap();
    catalog["profiles"].as_array_mut().unwrap().push(json!({
        "id": PROFILE,
        "default": false,
        "transport": {
            "kind": "ssh",
            "host": "127.0.0.1",
            "port": machine.port,
            "user": current_user(),
            "endpoint": { "kind": "unix_socket", "path": remote.socket_path },
            "connectTimeoutMs": 5_000
        },
        "auth": { "kind": "identity_file", "reference": "credential-profile:build-box" },
        "trust": { "kind": "known_hosts", "reference": "known-hosts-profile:build-box" },
        "expected": {
            "backendId": remote.backend_id,
            "generation": remote.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "capabilities": capabilities
        },
        "deadlineMs": 10_000
    }));
    fs::write(&catalog_path, format!("{catalog}\n")).unwrap();
    let references_path = computer.join("backend-ssh-references.json");
    let mut references: Value = fs::read(&references_path)
        .ok()
        .and_then(|source| serde_json::from_slice(&source).ok())
        .unwrap_or_else(|| {
            json!({ "schemaVersion": 1, "kind": "dure.backend_ssh_references", "references": [] })
        });
    let list = references["references"].as_array_mut().unwrap();
    list.push(json!({
        "reference": "known-hosts-profile:build-box",
        "kind": "known_hosts_file",
        "path": known_hosts,
    }));
    list.push(json!({
        "reference": "credential-profile:build-box",
        "kind": "identity_file",
        "path": identity,
    }));
    fs::write(&references_path, format!("{references}\n")).unwrap();
    for file in [&catalog_path, &references_path] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// Polls `read` until it answers `Some`, or fails after `limit`.
fn until<T>(limit: Duration, what: &str, mut read: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(value) = read() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(25));
    }
}

/// Leaves a message on the remote from its agent, as `dure send --to-client`
/// does there: its entry ID.
fn send(remote: &Path, recipient: &str, text: &str) -> String {
    let sent = ask(
        remote,
        "client_outbox.send",
        &["client_outbox.v1"],
        json!({
            "schemaVersion": 1,
            "recipient": { "agentId": recipient },
            "content": { "kind": "message", "text": text },
            "sender": { "agentId": SENDER }
        }),
    )
    .unwrap();
    sent["entryId"].as_str().unwrap().to_owned()
}

/// The entry's state on the remote, once it is no longer queued.
fn settled(remote: &Path, entry: &str, limit: Duration) -> (String, Duration) {
    let started = Instant::now();
    let state = until(limit, "the entry to settle", || {
        let status = ask(
            remote,
            "client_outbox.status",
            &["client_outbox.v1"],
            json!({ "schemaVersion": 1, "entryId": entry }),
        )
        .unwrap();
        let state = status["state"].as_str().unwrap().to_owned();
        (state != "queued").then_some(state)
    });
    (state, started.elapsed())
}

/// Both backends, the remote machine between them, and the computer's
/// profile of the remote. Each test has its own.
struct Lab {
    _temporary: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    machine: Machine,
    remote: PathBuf,
    computer: PathBuf,
    computer_hmux: PathBuf,
}

impl Lab {
    fn start(outbox: bool) -> Self {
        let temporary = tempfile::Builder::new()
            .prefix("dure-client-link-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let lab = temporary.path().to_owned();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (remote, _) = backend_home(&lab, "remote", |root| {
            let hmux = root.join("hmux");
            write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
            hmux
        });
        seed_agent(&runtime, &remote, SENDER, "workspace-remote-sender");
        let (computer, computer_hmux) = backend_home(&lab, "computer", |root| {
            write_provider_runtime_integration_fixture(root);
            write_session_query_fixture(root)
        });
        seed_recipient(&runtime, &computer);
        let machine = Machine::start(&lab);
        add_profile(&computer, &lab, &machine, &read_descriptor(&remote), outbox);
        Self {
            _temporary: temporary,
            runtime,
            machine,
            remote,
            computer,
            computer_hmux,
        }
    }

    /// The person consents, as at a terminal on Linux: by typing the host.
    fn consent(&self) {
        let consented = ask(
            &self.computer,
            "client_link.consent.put",
            &["client_link.v1"],
            json!({ "schemaVersion": 1, "profileId": PROFILE, "scope": "any", "typedHost": "127.0.0.1" }),
        )
        .unwrap();
        assert_eq!(consented["consent"]["profileId"], PROFILE, "{consented}");
    }

    fn withdraw(&self) {
        let withdrawn = ask(
            &self.computer,
            "client_link.consent.remove",
            &["client_link.v1"],
            json!({ "schemaVersion": 1, "profileId": PROFILE }),
        )
        .unwrap();
        assert_eq!(withdrawn["removed"], true, "{withdrawn}");
    }

    /// The link to the remote, as `dure profiles messages` shows it.
    fn link(&self) -> Value {
        let consents = ask(
            &self.computer,
            "client_link.consents",
            &["client_link.v1"],
            json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        consents["consents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["consent"]["profileId"] == PROFILE)
            .map_or(Value::Null, |entry| entry["link"].clone())
    }

    /// Waits until the remote takes messages for this computer, which it
    /// does once the computer's link read there.
    fn linked(&self) {
        until(Duration::from_secs(20), "the link's first read", || {
            let clients = ask(
                &self.remote,
                "client_outbox.clients",
                &["client_outbox.v1"],
                json!({ "schemaVersion": 1 }),
            )
            .unwrap();
            (!clients["clients"].as_array().unwrap().is_empty()).then_some(())
        });
    }

    /// The Messages the computer's backend opened for messages from the
    /// remote, by interaction ID.
    fn delivered_messages(&self) -> Vec<String> {
        let database = self.computer.join("backend/application-state.sqlite3");
        self.runtime.block_on(async {
            let mut connection =
                SqliteConnection::connect(&format!("sqlite://{}?mode=ro", database.display()))
                    .await
                    .unwrap();
            let rows: Vec<(String,)> = sqlx::query_as(
                "SELECT interaction_id FROM workflow_interactions \
                 WHERE interaction_id LIKE 'message.client-link.%' ORDER BY interaction_id",
            )
            .fetch_all(&mut connection)
            .await
            .unwrap();
            rows.into_iter().map(|(id,)| id).collect()
        })
    }

    fn stop(self) {
        stop_owned_service(&self.computer, &read_descriptor(&self.computer));
        stop_owned_service(&self.remote, &read_descriptor(&self.remote));
    }
}

#[test]
fn a_message_from_an_agent_on_a_remote_backend_reaches_an_agent_here_over_ssh() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();

    // Every message reaches the agent's inbox and settles delivered, each
    // within the prompt the plan names.
    let mut latencies = Vec::new();
    for n in 0..5 {
        let entry = send(&lab.remote, RECIPIENT, &format!("the build is green ({n})"));
        let (state, latency) = settled(&lab.remote, &entry, Duration::from_secs(20));
        assert_eq!(state, "delivered", "entry {n}");
        latencies.push(latency);
    }
    latencies.sort();
    eprintln!("send to inbox: {latencies:?}");
    assert!(latencies[latencies.len() - 1] < PROMPT, "{latencies:?}");
    assert_eq!(lab.delivered_messages().len(), 5);

    // An agent this computer doesn't have gets nothing, and the remote
    // learns it at once.
    let entry = send(&lab.remote, "agent-nowhere", "is anyone there");
    assert_eq!(
        settled(&lab.remote, &entry, Duration::from_secs(20)).0,
        "not_delivered"
    );
    assert_eq!(lab.link()["delivered"], 5, "{}", lab.link());
    assert_eq!(lab.link()["notDelivered"], 1, "{}", lab.link());
    lab.stop();
}

/// Off means off: a message left after the person withdrew consent stays on
/// the remote, unread, until they consent again.
#[test]
fn a_message_waits_on_the_remote_while_consent_is_withdrawn() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    let before = send(&lab.remote, RECIPIENT, "before");
    assert_eq!(
        settled(&lab.remote, &before, Duration::from_secs(20)).0,
        "delivered"
    );

    lab.withdraw();
    let during = send(&lab.remote, RECIPIENT, "while withdrawn");
    thread::sleep(Duration::from_secs(5));
    let status = ask(
        &lab.remote,
        "client_outbox.status",
        &["client_outbox.v1"],
        json!({ "schemaVersion": 1, "entryId": during }),
    )
    .unwrap();
    assert_eq!(status["state"], "queued", "{status}");
    assert_eq!(lab.delivered_messages().len(), 1);

    lab.consent();
    assert_eq!(
        settled(&lab.remote, &during, Duration::from_secs(20)).0,
        "delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 2);
    lab.stop();
}

/// A computer whose backend is killed while messages are on their way
/// delivers each of them once after it starts again: whatever it delivered
/// before it settled, its own records answer, and nothing is delivered twice.
#[test]
fn a_computer_killed_mid_delivery_delivers_each_message_once() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    // Six is the recipient's budget for a minute.
    let entries: Vec<String> = (0..6)
        .map(|n| send(&lab.remote, RECIPIENT, &format!("message {n}")))
        .collect();
    until(Duration::from_secs(20), "the first delivery", || {
        (!lab.delivered_messages().is_empty()).then_some(())
    });
    let killed = read_descriptor(&lab.computer);
    // SAFETY: the backend this test's home started, by its recorded ID.
    unsafe { libc::kill(killed.process_id, libc::SIGKILL) };
    wait_owned_service_exit(&killed);
    let delivered_before = lab.delivered_messages().len();

    let mut restarted = start_owned_service(&lab.computer, &lab.computer_hmux, &killed.generation);
    for entry in &entries {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(30)).0,
            "delivered"
        );
    }
    let delivered = lab.delivered_messages();
    eprintln!(
        "delivered before the kill: {delivered_before}, after: {}",
        delivered.len()
    );
    assert_eq!(delivered.len(), entries.len(), "{delivered:?}");
    stop_owned_child(
        &lab.computer,
        &read_descriptor(&lab.computer),
        &mut restarted,
    );
    stop_owned_service(&lab.remote, &read_descriptor(&lab.remote));
}

/// A flood from the remote spends the profile's budget, which can go into
/// debt by a page: 22 messages are read as pages of 16 and 6, 20 of them on
/// the burst and 2 owed. The next read waits until the budget, refilled one
/// every 5 seconds, is above zero again: about 15 seconds.
#[test]
fn a_flood_from_the_remote_holds_the_next_read_for_the_profiles_budget() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    let flood: Vec<String> = (0..22)
        .map(|n| send(&lab.remote, "agent-nowhere", &format!("flood {n}")))
        .collect();
    for entry in &flood {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(20)).0,
            "not_delivered"
        );
    }
    let after = send(&lab.remote, "agent-nowhere", "after the flood");
    let (state, waited) = settled(&lab.remote, &after, Duration::from_secs(40));
    eprintln!("the read after the flood waited {waited:?}");
    assert_eq!(state, "not_delivered");
    assert!(waited >= Duration::from_secs(10), "{waited:?}");
    lab.stop();
}

/// A remote whose backend predates the client outbox keeps nothing for this
/// computer: the link doesn't connect, and says why.
#[test]
fn an_older_remote_is_never_read() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(false);
    lab.consent();
    let link = until(Duration::from_secs(20), "the link to stop", || {
        let link = lab.link();
        (link["lastFailure"] == "unsupported").then_some(link)
    });
    assert_eq!(link["phase"], "parked", "{link}");
    let logins = fs::read_to_string(&lab.machine.log).unwrap_or_default();
    assert!(!logins.contains("Accepted publickey"), "{logins}");
    lab.stop();
}
