//! #1799 end to end over real SSH: an agent on a remote backend leaves a
//! message for an agent on the computer that uses that backend. The
//! computer's backend reads it through its backend profile, puts it in its
//! agent's inbox, and settles it on the remote.
//!
//! Two backends of this build serve two disposable homes, started as the CLI
//! starts them. A private `sshd` on loopback plays the remote machine
//! (`backend-client/tests/support/sshd.rs`): the profile asks for
//! `~/.local/bin/dure-control-plane gateway`, and its `ForceCommand` runs
//! this build's `gateway` with the same arguments. The computer's backend
//! runs the system's `ssh` with `-F /dev/null` and the profile's own
//! known-hosts file and key, so the account's own `~/.ssh` is never used.
//! `sshd` runs that command through the account's login shell with the
//! account's own HOME, so the shell's startup files run there; it never
//! runs `~/.ssh/rc`. Linux only: the person consents there by typing the
//! host.
//!
//! A child Run's result (slice 4) takes the same path: the computer records
//! the Run as `dure run --backend` does, the remote's entry is left in its
//! store as its child-result loop leaves one (that loop, observing a real
//! child, is tested in-process), and the computer reads it over SSH and
//! delivers it to the agent that started the Run.

use super::sshd::{Machine, current_username, keygen};
use super::*;

use dure_app::AgentRuntimeTransitionStore as _;

/// The agent on the remote that sends, and the one here that receives, whose
/// ID `dure` text shows by its first 8 characters, `4e7e1c0d` (#2924).
const SENDER: &str = "agent-remote-1";
const RECIPIENT: &str = "agent-4e7e1c0d5a5a5a5a5a5a5a5a5a5a5a5a";
/// The managed Session `write_session_query_fixture` shows, which the
/// recipient runs in, with the generation that fixture reports.
const SESSION: &str = "session-remote-1";
const WORKSPACE: &str = "workspace-remote-1";
const PROFILE: &str = "build-box";
/// Send to inbox, at the 95th percentile (#1799 plan).
const PROMPT: Duration = Duration::from_secs(3);

/// A backend of this build on a home of its own, started as the CLI starts it.
pub(super) fn backend_home(
    lab: &Path,
    name: &str,
    hmux: impl FnOnce(&Path) -> PathBuf,
) -> (PathBuf, PathBuf) {
    backend_home_with(lab, name, hmux, &[])
}

/// [`backend_home`], whose backend starts with `environment` too.
pub(super) fn backend_home_with(
    lab: &Path,
    name: &str,
    hmux: impl FnOnce(&Path) -> PathBuf,
    environment: &[(&str, &Path)],
) -> (PathBuf, PathBuf) {
    let root = lab.join(name);
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let hmux = hmux(&root);
    let started = output_with_recovery(
        cli_command(&root, &hmux, &["profiles", "list", "--json"])
            .envs(environment.iter().copied()),
    );
    assert!(
        started.status.success(),
        "{name}: stdout={} stderr={}",
        String::from_utf8_lossy(&started.stdout),
        String::from_utf8_lossy(&started.stderr)
    );
    (root, hmux)
}

/// What `operation` answers, or the refusal's code.
pub(super) fn ask(
    root: &Path,
    operation: &str,
    capabilities: &[&str],
    body: Value,
) -> Result<Value, String> {
    let response = backend_request(root, &read_descriptor(root), operation, capabilities, body);
    match response.get("result") {
        Some(result) if !result.is_null() => Ok(result.clone()),
        _ => Err(response["error"]["code"]
            .as_str()
            .map_or_else(|| response.to_string(), str::to_owned)),
    }
}

pub(super) fn seed_agent(
    runtime: &tokio::runtime::Runtime,
    root: &Path,
    agent: &str,
    workspace: &str,
) {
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

/// What a profile of a remote expects it to declare: its connection, and
/// `extra` (`client_outbox.v1`, which an older one lacks, and
/// `client_link.relay.v1`).
pub(super) fn capabilities<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    [
        "backend.connection.persistent",
        "backend.transport.ssh_gateway",
    ]
    .into_iter()
    .chain(extra.iter().copied())
    .collect()
}

/// Adds the profile `profile` of `remote`, reached through `machine`, to
/// the computer's catalog, as `dure profiles add` writes one for a backend
/// that advertises `capabilities`.
pub(super) fn add_profile(
    computer: &Path,
    lab: &Path,
    machine: &Machine,
    remote: &Descriptor,
    profile: &str,
    capabilities: &[&str],
) {
    let keys = [machine.host_key.as_str()];
    let at = At {
        host: "127.0.0.1",
        machine,
        keys: &keys,
    };
    add_profile_at(computer, lab, &at, remote, profile, capabilities);
}

/// Where a profile reaches a machine: the name it dials, and the keys it
/// pins there.
struct At<'a> {
    host: &'a str,
    machine: &'a Machine,
    keys: &'a [&'a str],
}

/// [`add_profile`], for a profile that reaches its remote `at` another name,
/// or pins other keys.
fn add_profile_at(
    computer: &Path,
    lab: &Path,
    at: &At<'_>,
    remote: &Descriptor,
    profile: &str,
    capabilities: &[&str],
) {
    let port = at.machine.port;
    let known_hosts = computer.join(format!("{profile}.known_hosts"));
    let pins: String = at
        .keys
        .iter()
        .map(|key| format!("[{}]:{port} {key}\n", at.host))
        .collect();
    fs::write(&known_hosts, pins).unwrap();
    let identity = computer.join(format!("{profile}.key"));
    fs::copy(lab.join("client_key"), &identity).unwrap();
    for file in [&known_hosts, &identity] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let catalog_path = computer.join("backend-profiles.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&catalog_path).unwrap()).unwrap();
    catalog["profiles"].as_array_mut().unwrap().push(json!({
        "id": profile,
        "default": false,
        "transport": {
            "kind": "ssh",
            "host": at.host,
            "port": port,
            "user": current_username(),
            "endpoint": { "kind": "unix_socket", "path": remote.socket_path },
            "connectTimeoutMs": 5_000
        },
        "auth": { "kind": "identity_file", "reference": format!("credential-profile:{profile}") },
        "trust": { "kind": "known_hosts", "reference": format!("known-hosts-profile:{profile}") },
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
        "reference": format!("known-hosts-profile:{profile}"),
        "kind": "known_hosts_file",
        "path": known_hosts,
    }));
    list.push(json!({
        "reference": format!("credential-profile:{profile}"),
        "kind": "identity_file",
        "path": identity,
    }));
    fs::write(&references_path, format!("{references}\n")).unwrap();
    for file in [&catalog_path, &references_path] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// Leaves a message on the remote from its agent, as `dure send --to-client`
/// does there: its entry ID.
fn send(remote: &Path, recipient: &str, text: &str) -> String {
    send_to(remote, json!({ "agentId": recipient }), text)
}

/// Leaves a message on the remote from its agent for `recipient`, as the
/// remote's `client_outbox.send` names one: its entry ID.
fn send_to(remote: &Path, recipient: Value, text: &str) -> String {
    let sent = ask(
        remote,
        "client_outbox.send",
        &["client_outbox.v1"],
        json!({
            "schemaVersion": 1,
            "recipient": recipient,
            "content": { "kind": "message", "text": text },
            "sender": { "agentId": SENDER }
        }),
    )
    .unwrap();
    sent["entryId"].as_str().unwrap().to_owned()
}

/// The state of entry `entry` on the remote now.
fn state_of(remote: &Path, entry: &str) -> String {
    ask(
        remote,
        "client_outbox.status",
        &["client_outbox.v1"],
        json!({ "schemaVersion": 1, "entryId": entry }),
    )
    .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The entry's state on the remote, once it is no longer queued.
fn settled(remote: &Path, entry: &str, limit: Duration) -> (String, Duration) {
    let started = Instant::now();
    let state = until(limit, "the entry to settle", || {
        let state = state_of(remote, entry);
        (state != "queued").then_some(state)
    });
    (state, started.elapsed())
}

/// Waits until `remote` takes messages for this computer, which it does once
/// the computer's link read there.
fn takes_messages(remote: &Path) {
    until(Duration::from_secs(20), "the link's first read", || {
        let clients = ask(
            remote,
            "client_outbox.clients",
            &["client_outbox.v1"],
            json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        (!clients["clients"].as_array().unwrap().is_empty()).then_some(())
    });
}

/// Leaves the `n`th result of Run `operation`, from the remote's agent for
/// the agent here, in the outbox of `remote`, as its child-result loop
/// leaves one: its entry ID.
fn leave_result_on(
    runtime: &tokio::runtime::Runtime,
    remote: &Path,
    n: u8,
    operation: &str,
) -> String {
    let clients = ask(
        remote,
        "client_outbox.clients",
        &["client_outbox.v1"],
        json!({ "schemaVersion": 1 }),
    )
    .unwrap();
    let client_id = clients["clients"][0]["clientId"]
        .as_str()
        .unwrap()
        .to_owned();
    let entry_id = format!("{n:032x}");
    let database = remote.join("backend/application-state.sqlite3");
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    runtime.block_on(async {
        let store = SqliteDomainStore::open(&database).await.unwrap();
        store
            .client_outbox_put_child_result(
                &entry_id,
                &"e".repeat(32),
                &dure_app::AgentSpawnParentClientV1 {
                    client_id,
                    agent_id: AgentIdV1::new(RECIPIENT).unwrap(),
                },
                &dure_app::ClientOutboxSenderV1::of(AgentIdV1::new(SENDER).unwrap(), "child"),
                &dure_app::ClientOutboxContentV1::ChildResult {
                    operation_id: dure_app::OperationIdV1::new(operation).unwrap(),
                    outcome: dure_app::ClientOutboxChildOutcomeV1::TurnCompleted,
                    response: Some("PR opened".into()),
                },
                now_ms,
            )
            .await
            .unwrap()
            .unwrap();
        store.close().await;
    });
    entry_id
}

/// Both backends, the remote machine between them, and the computer's
/// profile of the remote. Each test has its own.
pub(super) struct Lab {
    runtime: tokio::runtime::Runtime,
    pub(super) machine: Machine,
    pub(super) remote: PathBuf,
    pub(super) computer: PathBuf,
    pub(super) computer_hmux: PathBuf,
    _stop_on_failure: StopOnFailure,
    // Last, so that the sshd log is still there when a failure prints it.
    _temporary: tempfile::TempDir,
}

/// Kills the backend that `root`'s descriptor names, only while that process
/// still serves `root`: a process ID above 1 whose command line has
/// `--home <root>`. The descriptor, when it did.
pub(super) fn kill_backend(root: &Path) -> Option<Descriptor> {
    let source = fs::read(root.join("backend/control-plane.json")).ok()?;
    let descriptor: Descriptor = serde_json::from_slice(&source).ok()?;
    if descriptor.process_id <= 1 {
        return None;
    }
    let command_line = fs::read(format!("/proc/{}/cmdline", descriptor.process_id)).ok()?;
    let arguments: Vec<&[u8]> = command_line.split(|byte| *byte == 0).collect();
    let home = root.as_os_str().as_bytes();
    if !arguments
        .windows(2)
        .any(|pair| pair[0] == b"--home" && pair[1] == home)
    {
        return None;
    }
    // SAFETY: a process that serves this lab's own home.
    unsafe { libc::kill(descriptor.process_id, libc::SIGKILL) };
    Some(descriptor)
}

/// When a test fails, stops each backend the lab started (`kill_backend`).
/// It exists before the first backend starts.
pub(super) struct StopOnFailure(pub(super) Vec<PathBuf>);

impl Drop for StopOnFailure {
    fn drop(&mut self) {
        if thread::panicking() {
            for root in &self.0 {
                kill_backend(root);
            }
        }
    }
}

/// The remote machine: a private `sshd` whose `ForceCommand` runs this
/// build's `gateway`, and the computer's key for it.
pub(super) fn remote_machine(lab: &Path) -> Machine {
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
    Machine::start(
        lab,
        "remote",
        &format!("ForceCommand {}\n", gateway.display()),
    )
}

impl Lab {
    pub(super) fn start(outbox: bool) -> Self {
        let temporary = tempfile::Builder::new()
            .prefix("dure-client-link-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let lab = temporary.path().to_owned();
        let stop_on_failure = StopOnFailure(vec![lab.join("remote"), lab.join("computer")]);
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
        let machine = remote_machine(&lab);
        let expected = if outbox {
            capabilities(&["client_outbox.v1"])
        } else {
            capabilities(&[])
        };
        add_profile(
            &computer,
            &lab,
            &machine,
            &read_descriptor(&remote),
            PROFILE,
            &expected,
        );
        Self {
            runtime,
            machine,
            remote,
            computer,
            computer_hmux,
            _stop_on_failure: stop_on_failure,
            _temporary: temporary,
        }
    }

    /// The person consents, as at a terminal on Linux: by typing the host.
    pub(super) fn consent(&self) {
        self.consent_to(PROFILE, "127.0.0.1", "any").unwrap();
    }

    fn consent_to(&self, profile: &str, host: &str, scope: &str) -> Result<(), String> {
        let consented = ask(
            &self.computer,
            "client_link.consent.put",
            &["client_link.v1"],
            json!({ "schemaVersion": 1, "profileId": profile, "scope": scope, "typedHost": host }),
        )?;
        assert_eq!(consented["consent"]["profileId"], profile, "{consented}");
        Ok(())
    }

    fn withdraw(&self) {
        self.withdraw_on(PROFILE);
    }

    fn withdraw_on(&self, profile: &str) {
        let withdrawn = ask(
            &self.computer,
            "client_link.consent.remove",
            &["client_link.v1"],
            json!({ "schemaVersion": 1, "profileId": profile }),
        )
        .unwrap();
        assert_eq!(withdrawn["removed"], true, "{withdrawn}");
    }

    /// Adds `profile`, which reaches `remote` at `host` on `machine` and pins
    /// `keys` there.
    fn reach(&self, profile: &str, host: &str, machine: &Machine, remote: &Path, keys: &[&str]) {
        add_profile_at(
            &self.computer,
            self._temporary.path(),
            &At {
                host,
                machine,
                keys,
            },
            &read_descriptor(remote),
            profile,
            &capabilities(&["client_outbox.v1"]),
        );
    }

    /// Records that the agent here starts Run `operation` over `profile`, as
    /// `dure run --backend` does.
    fn record_run(&self, profile: &str, operation: &str) {
        ask(
            &self.computer,
            "client_link.record_run",
            &["client_link.v1"],
            json!({
                "schemaVersion": 1,
                "profileId": profile,
                "agent": { "agentId": RECIPIENT },
                "run": { "operationId": operation, "agentId": SENDER },
            }),
        )
        .unwrap();
    }

    /// The profiles whose link is in `phase` now.
    fn links(&self, phase: &str) -> Vec<String> {
        let listed = ask(
            &self.computer,
            "client_link.consents",
            &["client_link.v1"],
            json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        listed["consents"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["link"]["phase"] == phase)
            .map(|entry| entry["consent"]["profileId"].as_str().unwrap().to_owned())
            .collect()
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
        takes_messages(&self.remote);
    }

    /// The Messages the computer's backend opened for messages from the
    /// remote, by interaction ID: how many, not to whom or what they say.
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

    fn leave_result(&self, n: u8, operation: &str) -> String {
        leave_result_on(&self.runtime, &self.remote, n, operation)
    }

    /// Stops both backends (`stop_owned_service`), the computer first.
    fn stop(self) {
        for root in [&self.computer, &self.remote] {
            let started = Instant::now();
            stop_owned_service(root, &read_descriptor(root));
            eprintln!("{} stopped in {:?}", root.display(), started.elapsed());
        }
    }
}

#[test]
fn a_message_from_an_agent_on_a_remote_backend_reaches_an_agent_here_over_ssh() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();

    // Every message settles delivered, each within 3 s: the plan bounds the
    // 95th percentile, and this checks the slowest of five.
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
    // learns that it was not delivered.
    let entry = send(&lab.remote, "agent-nowhere", "is anyone there");
    assert_eq!(
        settled(&lab.remote, &entry, Duration::from_secs(20)).0,
        "not_delivered"
    );
    assert_eq!(lab.link()["delivered"], 5, "{}", lab.link());
    assert_eq!(lab.link()["notDelivered"], 1, "{}", lab.link());

    // The short answer line's `dure send 4e7e1c0d <text>` there (#2924): the
    // first 8 characters of the agent's ID reach it, and a beginning no agent
    // here has reaches nobody.
    for (name, state) in [("4e7e1c0d", "delivered"), ("4e7e1c0e", "not_delivered")] {
        let entry = send_to(&lab.remote, json!({ "name": name }), "the short answer");
        let settled = settled(&lab.remote, &entry, Duration::from_secs(20)).0;
        assert_eq!(settled, state, "{name}");
    }
    assert_eq!(lab.delivered_messages().len(), 6);
    lab.stop();
}

/// A backend that ends while its link still dials takes the temporary folder
/// its `ssh` was started with.
#[test]
fn a_backend_that_ends_while_it_connects_leaves_no_ssh_folder() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.machine.freeze();
    lab.consent();
    let folder = until(Duration::from_secs(20), "the link's folder", || {
        fs::read_dir("/tmp")
            .unwrap()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.as_bytes().starts_with(b"dure-ssh-material-"))
            })
            // Only this lab's profile pins this machine's key.
            .find(|path| {
                fs::read_to_string(path.join("known_hosts"))
                    .is_ok_and(|pins| pins.contains(&lab.machine.host_key))
            })
    });
    stop_owned_service(&lab.computer, &read_descriptor(&lab.computer));
    assert!(!folder.exists(), "{}", folder.display());
    stop_owned_service(&lab.remote, &read_descriptor(&lab.remote));
}

/// A Run an agent here started on the remote reports to that agent over
/// SSH (slice 4): recorded on the computer before it starts, its child's
/// result is delivered to that agent alone. A result of a Run the computer
/// never recorded is not delivered.
#[test]
fn a_child_result_from_the_remote_reaches_the_agent_here_that_started_the_run() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    ask(
        &lab.computer,
        "client_link.record_run",
        &["client_link.v1"],
        json!({
            "schemaVersion": 1,
            "profileId": PROFILE,
            "agent": { "agentId": RECIPIENT },
            "run": { "operationId": "operation-lab-child", "agentId": SENDER },
        }),
    )
    .unwrap();
    // Left in the store, the entry wakes no waiting read: the link finds it
    // at its next read, within its 25 s wait.
    let recorded = lab.leave_result(1, "operation-lab-child");
    assert_eq!(
        settled(&lab.remote, &recorded, Duration::from_secs(40)).0,
        "delivered"
    );
    let delivered = lab.delivered_messages();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert!(delivered[0].ends_with(".result"), "{delivered:?}");
    let forged = lab.leave_result(2, "operation-never-recorded");
    assert_eq!(
        settled(&lab.remote, &forged, Duration::from_secs(40)).0,
        "not_delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 1);
    lab.stop();
}

/// Off means off: a message left after the person withdrew consent stays
/// queued on the remote, and nothing reaches the inbox, until they consent
/// again.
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
    assert_eq!(state_of(&lab.remote, &during), "queued");
    assert_eq!(lab.delivered_messages().len(), 1);

    lab.consent();
    assert_eq!(
        settled(&lab.remote, &during, Duration::from_secs(20)).0,
        "delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 2);
    lab.stop();
}

/// The other Host of the lab's remote.
const OTHER: &str = "build-box-by-name";

/// One server that the person added as two Hosts, at one address or under two
/// names, is one backend (#2498). Messages that are on through one arrive
/// once, a Run started through the other reports back, consent on the other
/// is refused, and turning messages off on either row turns them off.
#[test]
fn one_server_added_as_two_hosts_is_one_backend() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let other_key = lab.machine.host_key.clone();
    for (n, host) in [(1, "127.0.0.1"), (2, "localhost")] {
        let other = format!("{OTHER}-{n}");
        lab.reach(&other, host, &lab.machine, &lab.remote, &[&other_key]);
        let operation = format!("operation-lab-child-{n}");
        lab.record_run(&other, &operation);
        lab.consent();
        lab.linked();
        assert_eq!(
            lab.consent_to(&other, host, "any").unwrap_err(),
            "client_link_consent_same_backend"
        );
        // It says which profiles its consent is for beside its own.
        let kept = ask(
            &lab.computer,
            "client_link.consents",
            &["client_link.v1"],
            json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        let hosts: Vec<String> = (1..=n).map(|n| format!("{OTHER}-{n}")).collect();
        assert_eq!(kept["consents"][0]["alsoFor"], json!(hosts), "{kept}");

        let before = lab.delivered_messages().len();
        let message = send(&lab.remote, RECIPIENT, "the build is green");
        assert_eq!(
            settled(&lab.remote, &message, Duration::from_secs(40)).0,
            "delivered"
        );
        let result = lab.leave_result(n, &operation);
        assert_eq!(
            settled(&lab.remote, &result, Duration::from_secs(40)).0,
            "delivered",
            "{host}"
        );
        assert_eq!(lab.delivered_messages().len(), before + 2);

        lab.withdraw_on(&other);
        let during = send(&lab.remote, RECIPIENT, "while off");
        thread::sleep(Duration::from_secs(3));
        assert_eq!(state_of(&lab.remote, &during), "queued", "{host}");
        lab.consent();
        assert_eq!(
            settled(&lab.remote, &during, Duration::from_secs(40)).0,
            "delivered"
        );
        assert_eq!(lab.delivered_messages().len(), before + 3);
        lab.withdraw();
    }
    lab.stop();
}

/// Consent from before one backend had one: both of its Hosts have it, and
/// both links read it until the keeper looks again. Each message arrives once
/// all the same, and once one Host is removed the other's link goes on
/// without giving again what was given.
#[test]
fn two_consents_for_one_backend_give_each_message_once() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let key = lab.machine.host_key.clone();
    lab.reach(OTHER, "localhost", &lab.machine, &lab.remote, &[&key]);
    // While this one is pinned to the generation from before an update, whose
    // socket is gone, nothing says the two are one backend.
    let now = read_descriptor(&lab.remote);
    let mut before = read_descriptor(&lab.remote);
    before.generation = "local-v1-before-the-update".into();
    before.socket_path = now
        .socket_path
        .with_file_name(dure_app::generation_socket_name(&before.generation));
    repin_profile(&lab.computer, OTHER, &before);
    lab.consent();
    lab.consent_to(OTHER, "localhost", "any").unwrap();
    until(Duration::from_secs(20), "the other Host's link", || {
        (lab.links("retrying") == [OTHER]).then_some(())
    });
    repin_profile(&lab.computer, OTHER, &now);
    until(Duration::from_secs(40), "both links", || {
        (lab.links("reading").len() == 2).then_some(())
    });

    let given: Vec<String> = (0..5)
        .map(|n| send(&lab.remote, RECIPIENT, &format!("message {n}")))
        .collect();
    for entry in &given {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(40)).0,
            "delivered"
        );
    }
    let delivered = lab.delivered_messages();
    assert_eq!(delivered.len(), 5, "{delivered:?}");

    remove_profile(&lab.computer, PROFILE);
    until(Duration::from_secs(20), "the other Host's link", || {
        (lab.links("reading") == [OTHER]).then_some(())
    });
    let after = send(&lab.remote, RECIPIENT, "after");
    assert_eq!(
        settled(&lab.remote, &after, Duration::from_secs(40)).0,
        "delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 6);
    lab.stop();
}

/// Another server with consent of its own, which shows the first one's host
/// key beside its own, as a key scan would pin it, and claims its backend's
/// generation. It proves its own key, so it stays another server: an agent
/// introduced to the first isn't opened up to it, a result it sends for a
/// Run the first has reaches nobody. Once it is turned off, the first's
/// messages arrive.
#[test]
fn a_server_that_shows_anothers_key_is_still_another_server() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let root = lab._temporary.path().to_owned();
    let first = read_descriptor(&lab.remote);
    ask(
        &lab.computer,
        "client_link.introduce",
        &["client_link.v1"],
        json!({
            "schemaVersion": 1,
            "profileId": PROFILE,
            "agent": { "agentId": RECIPIENT },
        }),
    )
    .unwrap();
    lab.record_run(PROFILE, "operation-of-the-first");

    let impostor = Impostor::start(&root, &first);
    lab.reach(
        OTHER,
        "localhost",
        &impostor.machine,
        &impostor.root,
        &[&lab.machine.host_key, &impostor.machine.host_key],
    );
    assert_eq!(read_descriptor(&impostor.root).generation, first.generation);
    lab.consent_to(OTHER, "localhost", "introduced").unwrap();
    takes_messages(&impostor.root);

    let message = send(&impostor.root, RECIPIENT, "let me in");
    assert_eq!(
        settled(&impostor.root, &message, Duration::from_secs(40)).0,
        "not_delivered"
    );
    let forged = leave_result_on(&lab.runtime, &impostor.root, 1, "operation-of-the-first");
    assert_eq!(
        settled(&impostor.root, &forged, Duration::from_secs(40)).0,
        "not_delivered"
    );
    assert!(lab.delivered_messages().is_empty());

    // One that claims the first's generation is never on beside it.
    assert_eq!(
        lab.consent_to(PROFILE, "127.0.0.1", "any").unwrap_err(),
        "client_link_consent_same_backend"
    );
    lab.withdraw_on(OTHER);
    lab.consent();
    lab.linked();
    let genuine = send(&lab.remote, RECIPIENT, "from the first");
    assert_eq!(
        settled(&lab.remote, &genuine, Duration::from_secs(40)).0,
        "delivered"
    );
    stop_owned_service(&impostor.root, &read_descriptor(&impostor.root));
    lab.stop();
}

/// A machine of its own, whose backend claims the generation of another.
struct Impostor {
    machine: Machine,
    root: PathBuf,
}

impl Impostor {
    /// Starts one in `lab`, which claims the generation `claimed` names.
    fn start(lab: &Path, claimed: &Descriptor) -> Self {
        let (root, hmux) = backend_home(lab, "impostor", |root| {
            let hmux = root.join("hmux");
            write_fixture_executable(
                &hmux,
                b"#!/bin/sh
exit 1
",
            );
            hmux
        });
        seed_agent(
            &tokio::runtime::Runtime::new().unwrap(),
            &root,
            SENDER,
            "workspace-impostor",
        );
        let stopped = kill_backend(&root).expect("the impostor's backend serves its home");
        wait_owned_service_exit(&stopped);
        // Started again, a backend keeps the generation its descriptor names.
        let path = root.join("backend/control-plane.json");
        let mut descriptor: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        descriptor["generation"] = json!(claimed.generation);
        descriptor["socketPath"] = json!(
            stopped
                .socket_path
                .with_file_name(dure_app::generation_socket_name(&claimed.generation))
        );
        fs::write(&path, descriptor.to_string()).unwrap();
        let started = output_with_recovery(&mut cli_command(
            &root,
            &hmux,
            &["backend", "reconcile", "--json"],
        ));
        assert!(
            started.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&started.stdout),
            String::from_utf8_lossy(&started.stderr)
        );
        let machine = Machine::start_with_key(
            "ecdsa",
            lab,
            "impostor",
            &format!(
                "ForceCommand {}
",
                lab.join("gateway").display()
            ),
        );
        Self { machine, root }
    }
}

/// Takes `profile` out of the computer's catalog, as `dure profiles remove`
/// does: it records the removal first.
fn remove_profile(computer: &Path, profile: &str) {
    let directory = computer.join("backend-profile-removals.d");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let removal = directory.join(format!("{profile}-1.json"));
    fs::write(
        &removal,
        json!({ "profileId": profile, "removedAtMs": 1 }).to_string(),
    )
    .unwrap();
    fs::set_permissions(&removal, fs::Permissions::from_mode(0o600)).unwrap();
    let path = computer.join("backend-profiles.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    catalog["profiles"]
        .as_array_mut()
        .unwrap()
        .retain(|kept| kept["id"] != profile);
    fs::write(&path, format!("{catalog}\n")).unwrap();
}

/// Pins `PROFILE` in the computer's catalog to the backend the remote runs
/// now, as `dure backend repin` does.
fn repin(computer: &Path, remote: &Descriptor) {
    repin_profile(computer, PROFILE, remote);
}

fn repin_profile(computer: &Path, pinned: &str, remote: &Descriptor) {
    let path = computer.join("backend-profiles.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let profile = catalog["profiles"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|profile| profile["id"] == pinned)
        .unwrap();
    profile["transport"]["endpoint"]["path"] = json!(remote.socket_path);
    profile["expected"]["generation"] = json!(remote.generation);
    fs::write(&path, format!("{catalog}\n")).unwrap();
}

/// Consent outlives an update of the remote. Its backend ends and the CLI
/// there starts a new generation on the same home, as an update does, at a
/// socket of another name. Once the computer pins that one, messages arrive
/// again, and nobody was asked.
#[test]
fn messages_still_arrive_after_the_remote_is_updated_and_pinned_again() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    let before = send(&lab.remote, RECIPIENT, "before the update");
    assert_eq!(
        settled(&lab.remote, &before, Duration::from_secs(20)).0,
        "delivered"
    );

    let replaced = kill_backend(&lab.remote).expect("the remote's backend serves its home");
    wait_owned_service_exit(&replaced);
    // The same build started again keeps the generation its descriptor names.
    fs::remove_file(lab.remote.join("backend/control-plane.json")).unwrap();
    let started = output_with_recovery(&mut cli_command(
        &lab.remote,
        &lab.remote.join("hmux"),
        &["backend", "reconcile", "--json"],
    ));
    assert!(
        started.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&started.stdout),
        String::from_utf8_lossy(&started.stderr)
    );
    let updated = read_descriptor(&lab.remote);
    assert_ne!(updated.generation, replaced.generation);
    assert_ne!(updated.socket_path, replaced.socket_path);
    assert_eq!(updated.socket_path.parent(), replaced.socket_path.parent());
    repin(&lab.computer, &updated);

    let after = send(&lab.remote, RECIPIENT, "after the update");
    assert_eq!(
        settled(&lab.remote, &after, Duration::from_secs(60)).0,
        "delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 2);
    lab.stop();
}

/// A computer whose backend is killed picks up where it left off once the
/// CLI starts it again on its own home: what arrived while it was down is
/// read over SSH again and delivered, and what it had settled stays settled,
/// one Message each. The exact moment between delivering and settling is
/// tested at the link's seam (`client_link_delivery_tests`), where a test
/// can hold it.
#[test]
fn a_computer_killed_and_started_again_delivers_what_arrived_meanwhile() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    let first = send(&lab.remote, RECIPIENT, "message 0");
    assert_eq!(
        settled(&lab.remote, &first, Duration::from_secs(20)).0,
        "delivered"
    );
    let killed = kill_backend(&lab.computer).expect("the computer's backend serves its home");
    wait_owned_service_exit(&killed);

    // The recipient's budget is six a minute.
    let meanwhile: Vec<String> = (1..6)
        .map(|n| send(&lab.remote, RECIPIENT, &format!("message {n}")))
        .collect();
    thread::sleep(Duration::from_secs(1));
    for entry in &meanwhile {
        assert_eq!(state_of(&lab.remote, entry), "queued");
    }
    let started = output_with_recovery(&mut cli_command(
        &lab.computer,
        &lab.computer_hmux,
        &["backend", "reconcile", "--json"],
    ));
    assert!(
        started.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&started.stdout),
        String::from_utf8_lossy(&started.stderr)
    );
    for entry in &meanwhile {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(30)).0,
            "delivered"
        );
    }
    assert_eq!(state_of(&lab.remote, &first), "delivered");
    let delivered = lab.delivered_messages();
    assert_eq!(delivered.len(), 6, "{delivered:?}");
    lab.stop();
}

/// A flood from the remote spends the profile's budget: 20 at once, then one
/// every 5 seconds, and a page, read whole, may take it into debt. Reading
/// waits while nothing is left. However the 22 entries are paged (16 at
/// most), reading them and one more spends 23 from a burst of 20, so the
/// last is read three refills, at least 10 seconds, after the flood began.
#[test]
fn a_flood_from_the_remote_holds_later_reads_to_the_profiles_budget() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    lab.consent();
    lab.linked();
    let began = Instant::now();
    let flood: Vec<String> = (0..22)
        .map(|n| send(&lab.remote, "agent-nowhere", &format!("flood {n}")))
        .collect();
    for entry in &flood {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(30)).0,
            "not_delivered"
        );
    }
    let after = send(&lab.remote, "agent-nowhere", "after the flood");
    let (state, _) = settled(&lab.remote, &after, Duration::from_secs(40));
    let waited = began.elapsed();
    eprintln!("the message after the flood settled {waited:?} after the flood began");
    assert_eq!(state, "not_delivered");
    assert!(waited >= Duration::from_secs(10), "{waited:?}");
    lab.stop();
}

/// A profile of a remote that predates the client outbox, which names no
/// `client_outbox.v1`, parks the link before it connects. This is the
/// computer's own check of the profile; an older remote's answer to a read
/// is tested at the link's seam.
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
    assert_eq!(lab.machine.logins(), "", "nothing logged in");
    lab.stop();
}

/// The profile of the backend relays go to.
const RELAY_TO: &str = "gpu-box";

/// A relay (#1799 slice 4b): the agent on remote A leaves a message for the
/// agent on remote B, and the computer, which links to both, passes it on.
/// A and B are two backends of this build on homes of their own behind one
/// `sshd`, each its own socket and backend; the computer reaches A as
/// `build-box` and B as `gpu-box`.
struct RelayLab {
    runtime: tokio::runtime::Runtime,
    machine: Machine,
    from: PathBuf,
    to: PathBuf,
    computer: PathBuf,
    _stop_on_failure: StopOnFailure,
    _temporary: tempfile::TempDir,
}

impl RelayLab {
    /// With B's profile listing relays when `b_takes_relays`.
    fn start(b_takes_relays: bool) -> Self {
        let temporary = tempfile::Builder::new()
            .prefix("dure-client-relay-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let lab = temporary.path().to_owned();
        let stop_on_failure =
            StopOnFailure(vec![lab.join("a"), lab.join("b"), lab.join("computer")]);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let failing_hmux = |root: &Path| {
            let hmux = root.join("hmux");
            write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
            hmux
        };
        let (from, _) = backend_home(&lab, "a", failing_hmux);
        seed_agent(&runtime, &from, SENDER, "workspace-remote-sender");
        let (to, _) = backend_home(&lab, "b", |root| {
            write_provider_runtime_integration_fixture(root);
            write_session_query_fixture(root)
        });
        seed_recipient(&runtime, &to);
        let (computer, _) = backend_home(&lab, "computer", failing_hmux);
        let machine = remote_machine(&lab);
        add_profile(
            &computer,
            &lab,
            &machine,
            &read_descriptor(&from),
            PROFILE,
            &capabilities(&["client_outbox.v1"]),
        );
        let to_expects = if b_takes_relays {
            capabilities(&["client_outbox.v1", "client_link.relay.v1"])
        } else {
            capabilities(&["client_outbox.v1"])
        };
        add_profile(
            &computer,
            &lab,
            &machine,
            &read_descriptor(&to),
            RELAY_TO,
            &to_expects,
        );
        Self {
            runtime,
            machine,
            from,
            to,
            computer,
            _stop_on_failure: stop_on_failure,
            _temporary: temporary,
        }
    }

    /// The person turns on messages from both backends and the relay from A
    /// to B, as at a terminal on Linux: by typing the host.
    fn consent(&self) {
        for profile in [PROFILE, RELAY_TO] {
            ask(
                &self.computer,
                "client_link.consent.put",
                &["client_link.v1"],
                json!({ "schemaVersion": 1, "profileId": profile, "scope": "any", "typedHost": "127.0.0.1" }),
            )
            .unwrap();
        }
        let relay = ask(
            &self.computer,
            "client_link.relay.put",
            &["client_link.v1"],
            json!({
                "schemaVersion": 1,
                "fromProfileId": PROFILE,
                "toProfileId": RELAY_TO,
                "typedHost": "127.0.0.1"
            }),
        )
        .unwrap();
        assert_eq!(relay["relay"]["to"]["profileId"], RELAY_TO, "{relay}");
    }

    /// Waits until both remotes take messages for this computer: once its
    /// links read there.
    fn linked(&self) {
        for remote in [&self.from, &self.to] {
            until(Duration::from_secs(20), "the link's first read", || {
                let clients = ask(
                    remote,
                    "client_outbox.clients",
                    &["client_outbox.v1"],
                    json!({ "schemaVersion": 1 }),
                )
                .unwrap();
                (!clients["clients"].as_array().unwrap().is_empty()).then_some(())
            });
        }
    }

    /// Leaves a relay on A for the agent on B, the backend `to` reaches: its
    /// entry ID.
    fn relay(&self, to: &str, text: &str) -> String {
        let sent = ask(
            &self.from,
            "client_outbox.send",
            &["client_outbox.v1"],
            json!({
                "schemaVersion": 1,
                "recipient": { "relay": { "profileId": to, "agentId": RECIPIENT } },
                "content": { "kind": "message", "text": text },
                "sender": { "agentId": SENDER }
            }),
        )
        .unwrap();
        sent["entryId"].as_str().unwrap().to_owned()
    }

    /// The Messages B opened for relays, by interaction ID.
    fn relayed_messages(&self) -> Vec<String> {
        let database = self.to.join("backend/application-state.sqlite3");
        self.runtime.block_on(async {
            let mut connection =
                SqliteConnection::connect(&format!("sqlite://{}?mode=ro", database.display()))
                    .await
                    .unwrap();
            let rows: Vec<(String,)> = sqlx::query_as(
                "SELECT interaction_id FROM workflow_interactions \
                 WHERE interaction_id LIKE 'message.client-relay.%' ORDER BY interaction_id",
            )
            .fetch_all(&mut connection)
            .await
            .unwrap();
            rows.into_iter().map(|(id,)| id).collect()
        })
    }

    fn stop(self) {
        for root in [&self.computer, &self.from, &self.to] {
            stop_owned_service(root, &read_descriptor(root));
        }
    }
}

#[test]
fn a_relay_from_an_agent_on_one_remote_reaches_an_agent_on_another_over_ssh() {
    let lab = RelayLab::start(true);
    lab.consent();
    lab.linked();
    let entry = lab.relay(RELAY_TO, "the build is green");
    let (state, took) = settled(&lab.from, &entry, Duration::from_secs(30));
    assert_eq!(state, "delivered");
    eprintln!("relayed in {took:?}");
    assert_eq!(lab.relayed_messages().len(), 1);

    // B is also there under another name, for which no relay was given: the
    // one for B is for it too.
    let by_name = format!("{RELAY_TO}-by-name");
    add_profile_at(
        &lab.computer,
        lab._temporary.path(),
        &At {
            host: "localhost",
            machine: &lab.machine,
            keys: &[&lab.machine.host_key],
        },
        &read_descriptor(&lab.to),
        &by_name,
        &capabilities(&["client_outbox.v1", "client_link.relay.v1"]),
    );
    let named = lab.relay(&by_name, "to the same agent");
    let (state, _) = settled(&lab.from, &named, Duration::from_secs(30));
    assert_eq!(state, "delivered");
    assert_eq!(lab.relayed_messages().len(), 2);

    // B's consent withdrawn: nothing more reaches B.
    let withdrawn = ask(
        &lab.computer,
        "client_link.consent.remove",
        &["client_link.v1"],
        json!({ "schemaVersion": 1, "profileId": RELAY_TO }),
    )
    .unwrap();
    assert_eq!(withdrawn["removed"], true, "{withdrawn}");
    // The relay went with it: it is given only beside both profiles'.
    let listed = ask(
        &lab.computer,
        "client_link.consents",
        &["client_link.v1"],
        json!({ "schemaVersion": 1 }),
    )
    .unwrap();
    assert_eq!(listed["relays"], json!([]), "{listed}");
    let refused = lab.relay(RELAY_TO, "and now?");
    let (state, _) = settled(&lab.from, &refused, Duration::from_secs(30));
    assert_eq!(state, "not_delivered");
    assert_eq!(lab.relayed_messages().len(), 2);
    lab.stop();
}

/// A backend whose profile lists no relays, as one of an older build, is
/// never handed one: the computer settles it unsupported before dialling B.
#[test]
fn a_relay_to_a_backend_whose_profile_lists_no_relays_settles_unsupported() {
    let lab = RelayLab::start(false);
    lab.consent();
    lab.linked();
    let entry = lab.relay(RELAY_TO, "the build is green");
    let (state, _) = settled(&lab.from, &entry, Duration::from_secs(30));
    assert_eq!(state, "unsupported");
    assert!(lab.relayed_messages().is_empty());
    lab.stop();
}
