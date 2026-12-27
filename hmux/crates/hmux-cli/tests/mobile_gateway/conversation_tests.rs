//! The phone's Chat for an agent on this server: `conversation_transcript`,
//! `conversation_images` and `conversation_attachments` served by the real
//! gateway binary for a real managed Host, reading the provider transcript
//! and the chat attachments from a disposable home.

use super::*;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, ManagedAgentStateReporter,
    ManagedAttachRequest, ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper,
    ManagedStopRequest, PermissionMode, ProviderConversationIdentitySeed, ReportWait,
};

const SESSION: &str = "conversation-session";
const WORKSPACE: &str = "conversation-workspace";
const CONVERSATION: &str = "0b9c3c8e-7a51-4d4f-9a3e-5f0c2f3b1d01";
/// A synthetic PNG: its signature and the header of a 960 × 540 image.
const PNG_960_540: &str = "iVBORw0KGgoAAAANSUhEUgAAA8AAAAIcCAYAAAA=";

#[path = "conversation_follow_tests.rs"]
mod follow;

struct AgentFixture {
    state: tempfile::TempDir,
    discovery_root: PathBuf,
    descriptor: SessionDescriptor,
}

impl AgentFixture {
    /// A managed Claude Code session whose launch named `CONVERSATION`, with
    /// its transcript in a Dure account profile of a disposable home.
    fn start() -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let home = state.path().join("home");
        std::fs::create_dir_all(home.join(".claude/projects")).unwrap();
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let created = ManagedSessionCreator::new(runtime_executable())
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    "conversation-create",
                    SESSION,
                    WORKSPACE,
                    "claude",
                    PermissionMode::Default,
                    &cwd,
                    vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
                    24,
                    80,
                )
                .unwrap()
                .with_conversation_identity(
                    ProviderConversationIdentitySeed::new("claude", CONVERSATION).unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        let fixture = Self {
            state,
            discovery_root,
            descriptor: created.session().descriptor().clone(),
        };
        fixture.write_transcript(&["Fix the build", "Done."]);
        fixture
    }

    fn home(&self) -> PathBuf {
        self.state.path().join("home")
    }

    fn write_transcript(&self, turns: &[&str]) {
        let records: Vec<_> = turns
            .iter()
            .enumerate()
            .map(|(index, text)| {
                if index % 2 == 0 {
                    serde_json::json!({ "type": "user", "message": { "content": text } })
                } else {
                    agent_record(text)
                }
            })
            .collect();
        self.write_records(&records);
    }

    /// Where the provider keeps the conversation: a Dure account profile.
    fn transcript_path(&self) -> PathBuf {
        self.home()
            .join(".dure/accounts/claude-work/projects/-srv-project")
            .join(format!("{CONVERSATION}.jsonl"))
    }

    /// Append records to the transcript, as the provider writes them.
    fn append_records(&self, records: &[serde_json::Value]) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(self.transcript_path())
            .unwrap();
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
        file.flush().unwrap();
    }

    /// Write the transcript, one record a line, and say where each starts.
    fn write_records(&self, records: &[serde_json::Value]) -> Vec<u64> {
        let path = self.transcript_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut lines = String::new();
        let mut offsets = Vec::new();
        for record in records {
            offsets.push(lines.len() as u64);
            lines.push_str(&record.to_string());
            lines.push('\n');
        }
        std::fs::write(path, lines).unwrap();
        offsets
    }

    fn fence(&self) -> SessionFence {
        SessionFence {
            workspace_id: self.descriptor.workspace_id.clone(),
            session_id: self.descriptor.session_id.clone(),
            runner_principal: self.descriptor.runner_principal.clone(),
            runner_instance: self.descriptor.runner_instance.clone(),
            channel_epoch: self.descriptor.channel_epoch.parse().unwrap(),
            host_instance_id: self.descriptor.host_instance_id.clone(),
            terminal_epoch: self.descriptor.terminal_epoch.clone(),
        }
    }

    fn ask_for(
        &self,
        fence: &SessionFence,
        after: Option<&serde_json::Value>,
    ) -> serde_json::Value {
        let mut question = serde_json::json!({ "expected_fence": fence, "limit": 50 });
        if let Some(after) = after {
            question["after"] = after.clone();
        }
        self.request(serde_json::json!({
            "gateway_request_version": 12,
            "request": { "conversation_transcript": question },
        }))
    }

    /// Ask for a message's images; the gateway's documents, in order.
    fn ask_images(&self, conversation: &str, record: u64) -> std::process::Output {
        self.ask_record(13, "conversation_images", conversation, record)
    }

    /// Ask for a message's pictures attached as files; the gateway's
    /// documents, in line order.
    fn ask_attachments(&self, conversation: &str, record: u64) -> std::process::Output {
        self.ask_record(14, "conversation_attachments", conversation, record)
    }

    fn ask_record(
        &self,
        version: u16,
        kind: &str,
        conversation: &str,
        record: u64,
    ) -> std::process::Output {
        let home = self.home();
        let mut request = serde_json::Map::new();
        request.insert(
            kind.to_string(),
            serde_json::json!({
                "expected_fence": self.fence(),
                "expected_conversation_id": conversation,
                "record": record,
            }),
        );
        let output = gateway_request_output_with_environment(
            &self.discovery_root,
            serde_json::json!({ "gateway_request_version": version, "request": request }),
            &self.environment(&home),
        );
        assert!(
            output.status.success(),
            "mobile-gateway request failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn request(&self, document: serde_json::Value) -> serde_json::Value {
        let home = self.home();
        gateway_request_with_environment(&self.discovery_root, document, &self.environment(&home))
    }

    /// The disposable home. The provider overrides are blanked so this
    /// process's own state root cannot answer for it.
    fn environment<'a>(&self, home: &'a Path) -> [(&'static str, &'a Path); 4] {
        [
            ("HOME", home),
            ("CLAUDE_CONFIG_DIR", Path::new("")),
            ("CODEX_HOME", Path::new("")),
            // The Dure home is the disposable one's `.dure`.
            ("DURE_HOME", Path::new("")),
        ]
    }

    fn ask(&self, after: Option<&serde_json::Value>) -> serde_json::Value {
        self.ask_for(&self.fence(), after)
    }

    fn report(&self, activity: AgentRuntimeActivity, turn_completed: bool) {
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        ManagedAgentStateReporter::new(runtime_executable(), &cwd, ReportWait::Patient)
            .with_discovery_root(&self.discovery_root)
            .report_agent_state(
                ManagedAttachRequest::new(SESSION, WORKSPACE).unwrap(),
                AgentStateReport {
                    approval_request: None,
                    question_request: None,
                    progress: None,
                    identity_only: false,
                    activity,
                    attention: AgentRuntimeAttention::None,
                    turn_completed,
                    turn_completion_id: None,
                    causality: None,
                    working_ttl_ms: None,
                    conversation_identity: None,
                    expected_observation: None,
                    background_work: false,
                    scheduled_only: false,
                    startup_gate: None,
                    turn_failure: None,
                    resolved_startup_gate: None,
                    compaction: None,
                },
            )
            .unwrap();
    }
}

impl Drop for AgentFixture {
    fn drop(&mut self) {
        let cwd = std::env::current_dir().unwrap();
        let fence = self.fence();
        let Ok(request) = ManagedStopRequest::new("conversation-stop", SESSION, WORKSPACE)
            .and_then(|request| {
                request.with_expected_fence(
                    fence.runner_principal,
                    fence.runner_instance,
                    fence.channel_epoch,
                    fence.host_instance_id,
                    fence.terminal_epoch,
                )
            })
        else {
            return;
        };
        let _ = ManagedSessionStopper::new(runtime_executable(), cwd)
            .with_discovery_root(&self.discovery_root)
            .stop(request);
    }
}

fn agent_record(text: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "assistant",
        "message": { "content": [{ "type": "text", "text": text }], "stop_reason": "end_turn" }
    })
}

fn texts(answer: &serde_json::Value) -> Vec<String> {
    answer["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["text"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_gateway_relays_only_state_and_conversation_identity_for_an_agent() {
    use hmux_host::local_protocol::{
        AGENT_RUNTIME_STATE_CAPABILITY, AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
        PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    };
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Waiting, false);
    let mut relay = RelayClient::spawn(&fixture.discovery_root, SESSION, "observer");
    let facts = [
        AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
        AGENT_RUNTIME_STATE_CAPABILITY,
        PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    ];
    let mut requested = facts.to_vec();
    requested.extend([
        "future_agent_fact_v1",
        "shared_terminal_input",
        "terminal_input_intent_v1",
    ]);
    relay.send(hello(fixture.fence(), AttachMode::Observer, &requested), 1);
    let FrameBody::HelloAck(ack) = relay.next_body() else {
        panic!("state-only attach was refused");
    };
    assert_eq!(ack.actual_fence, fixture.fence());
    assert_eq!(ack.selected_capabilities.len(), facts.len());
    for fact in facts {
        assert!(
            ack.selected_capabilities.iter().any(|c| c == fact),
            "{fact}"
        );
    }
    let FrameBody::AgentRuntimeState(seed) = relay.next_body() else {
        panic!("expected the current state without a terminal seed");
    };
    let FrameBody::ProviderConversationIdentity(identity) = relay.next_body() else {
        panic!("expected the conversation identity");
    };
    assert_eq!(identity.conversation_id, CONVERSATION);
    assert_eq!(identity.fence, fixture.fence());
    fixture.report(AgentRuntimeActivity::Waiting, true);
    let FrameBody::AgentRuntimeState(next) = relay.next_body() else {
        panic!("expected the completed turn");
    };
    assert!(next.revision > seed.revision);
    assert_eq!(next.turn_completed_count, seed.turn_completed_count + 1);
    relay.send(FrameBody::Detach(Detach { reason: None }), 2);
}

#[test]
fn a_server_session_is_read_by_its_fence_from_an_account_profile() {
    let fixture = AgentFixture::start();
    let answer = fixture.ask(None);
    assert_eq!(answer["hub_conversation_version"], 1, "{answer}");
    assert_eq!(answer["outcome"], "transcript", "{answer}");
    assert_eq!(answer["provider"], "claude");
    assert_eq!(answer["conversation_id"], CONVERSATION);
    assert_eq!(texts(&answer), ["Fix the build", "Done."]);
    assert_eq!(answer["final_response"], "Done.");
    assert_eq!(answer["history_complete"], true);
    assert_eq!(
        answer["cursor"]["terminal_epoch"],
        fixture.descriptor.terminal_epoch
    );
    assert_eq!(answer["cursor"]["conversation_id"], CONVERSATION);
    // The cursor names where the read ended, so a working agent's next read
    // takes only what was appended, and the phone may follow the transcript.
    assert!(
        answer["cursor"]["transcript"]["offset"].as_u64().unwrap() > 0,
        "{answer}"
    );

    // The shared native reader decodes the real gateway's bytes.
    let home = fixture.home();
    let encoded = gateway_request_output_with_environment(
        &fixture.discovery_root,
        serde_json::json!({
            "gateway_request_version": 12,
            "request": { "conversation_transcript": { "expected_fence": fixture.fence() } },
        }),
        &fixture.environment(&home),
    );
    let decoded: serde_json::Value =
        hmux_ssh_transport::conversation::read(&mut encoded.stdout.as_slice()).unwrap();
    assert_eq!(texts(&decoded), ["Fix the build", "Done."]);
}

/// A picture a message attached as a file is named in the transcript by its
/// line only inside this server's own chat attachments, and read back by that
/// line from the conversation the answer was from (#1749).
#[test]
fn a_picture_attached_as_a_file_is_named_and_read_only_inside_the_servers_chat_attachments() {
    use base64::Engine as _;
    let fixture = AgentFixture::start();
    let attachments = fixture.home().join(".dure/chat-attachments");
    std::fs::create_dir_all(attachments.join("phone-1")).unwrap();
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG_960_540)
        .unwrap();
    std::fs::write(attachments.join("phone-1/0-image.png"), &png).unwrap();
    std::fs::write(attachments.join("phone-1/1-notes.txt"), "words").unwrap();
    let outside = fixture.home().join("elsewhere.png");
    std::fs::write(&outside, &png).unwrap();
    let inside = attachments.join("phone-1/0-image.png");
    let text = format!(
        "Look\n\nRead the attached image 1 before starting: {}\nRead the attached image 2 before starting: {}\nRead the attached image 3 before starting: {}",
        inside.display(),
        attachments.join("phone-1/1-notes.txt").display(),
        outside.display(),
    );
    let offsets = fixture.write_records(&[
        serde_json::json!({ "type": "user", "message": { "content": text } }),
        agent_record("Seen."),
    ]);

    let answer = fixture.ask(None);
    assert_eq!(answer["outcome"], "transcript", "{answer}");
    // Only the picture inside this server's own chat attachments is named.
    assert_eq!(
        answer["entries"][0]["attachments"],
        serde_json::json!([{ "record": offsets[0], "index": 0 }]),
        "{answer}"
    );
    assert!(
        answer["entries"][1].get("attachments").is_none(),
        "{answer}"
    );

    let pictures = catalog_documents(&fixture.ask_attachments(CONVERSATION, offsets[0]).stdout);
    assert_eq!(pictures.len(), 1, "{pictures:?}");
    assert_eq!(pictures[0]["index"], 0);
    assert_eq!(pictures[0]["outcome"], "image");
    assert_eq!(pictures[0]["media_type"], "image/png");
    assert_eq!(pictures[0]["data_b64"], PNG_960_540);

    // Another conversation's record is refused as a whole, with no line.
    let moved = catalog_documents(
        &fixture
            .ask_attachments("another-conversation", offsets[0])
            .stdout,
    );
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert!(moved[0].get("index").is_none(), "{moved:?}");
    assert_eq!(moved[0]["outcome"], "refused");

    // Without the folder, nothing is named, and nothing is read.
    std::fs::rename(&attachments, fixture.home().join(".dure/moved")).unwrap();
    let answer = fixture.ask(None);
    assert!(
        answer["entries"][0].get("attachments").is_none(),
        "{answer}"
    );
    let none = catalog_documents(&fixture.ask_attachments(CONVERSATION, offsets[0]).stdout);
    assert_eq!(none.len(), 1, "{none:?}");
    assert!(none[0].get("index").is_none(), "{none:?}");
    assert_eq!(none[0]["outcome"], "unavailable");
}

/// A pasted image is named in the transcript by its place, never its bytes,
/// and read back by that place from the conversation the answer was from.
#[test]
fn a_pasted_image_is_named_by_the_transcript_and_read_by_its_place() {
    let fixture = AgentFixture::start();
    let offsets = fixture.write_records(&[
        serde_json::json!({
            "type": "user",
            "imagePasteIds": [1, 2],
            "message": { "role": "user", "content": [
                { "type": "text", "text": "[Image #1] [Image #2] [Image #9] what is this" },
                { "type": "image", "source": {
                    "type": "base64", "media_type": "image/png", "data": PNG_960_540,
                } },
                { "type": "image", "source": {
                    "type": "base64", "media_type": "image/svg+xml", "data": "PHN2Zz4=",
                } },
            ] },
        }),
        agent_record("A chart."),
    ]);
    let answer = fixture.ask(None);
    assert_eq!(answer["outcome"], "transcript", "{answer}");
    // The words stay as written; the phone places the image for its token.
    assert_eq!(
        texts(&answer),
        ["[Image #1] [Image #2] [Image #9] what is this", "A chart."]
    );
    assert_eq!(
        answer["entries"][0]["images"],
        serde_json::json!([
            {
                "record": offsets[0],
                "index": 0,
                "media_type": "image/png",
                "byte_size": 29,
                "width": 960,
                "height": 540,
                "paste_id": 1,
            },
            {
                "record": offsets[0],
                "index": 1,
                "media_type": "image/svg+xml",
                "byte_size": 5,
                "paste_id": 2,
            },
        ])
    );
    assert!(answer["entries"][1].get("images").is_none(), "{answer}");

    // Both images of the message, in their places, in one answer: the
    // second's place holds a type the phone doesn't show.
    let images = catalog_documents(&fixture.ask_images(CONVERSATION, offsets[0]).stdout);
    assert_eq!(images.len(), 2, "{images:?}");
    assert_eq!(images[0]["hub_conversation_version"], 1);
    assert_eq!(images[0]["outcome"], "image");
    assert_eq!(images[0]["media_type"], "image/png");
    assert_eq!(images[0]["data_b64"], PNG_960_540);
    assert_eq!(images[1]["outcome"], "unavailable");

    // The shared native reader decodes the real gateway's answer.
    let decoded: Vec<serde_json::Value> = hmux_ssh_transport::conversation::read_images(
        &mut fixture
            .ask_images(CONVERSATION, offsets[0])
            .stdout
            .as_slice(),
        &hmux_ssh_transport::conversation::ImagesAnswerLimits {
            document_bytes: dure_hub_protocol::conversation::MAX_IMAGE_RESULT_BYTES,
            documents: dure_hub_protocol::conversation::MAX_ENTRY_IMAGES,
            first_bytes_within: Duration::from_secs(1),
            idle: Duration::from_secs(1),
        },
    )
    .unwrap();
    assert_eq!(decoded, images);

    // Not the person's message, or not where a record starts.
    for record in [offsets[1], offsets[0] + 1] {
        let refused = catalog_documents(&fixture.ask_images(CONVERSATION, record).stdout);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0]["code"], "transcript_unavailable", "{refused:?}");
        assert!(refused[0].get("data_b64").is_none());
    }
    // Another conversation's place is not read.
    let moved = catalog_documents(
        &fixture
            .ask_images("4f1c2d3e-0000-4000-8000-000000000000", offsets[0])
            .stdout,
    );
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0]["code"], "identity_changed", "{moved:?}");
}

#[test]
fn the_same_turns_are_answered_unchanged_until_a_turn_completes() {
    let fixture = AgentFixture::start();
    fixture.report(AgentRuntimeActivity::Waiting, false);
    let first = fixture.ask(None);
    assert_eq!(first["outcome"], "transcript", "{first}");
    let cursor = first["cursor"].clone();

    // The provider file moves mid-turn; the Host's turns do not.
    fixture.write_transcript(&["Fix the build", "Done.", "And the tests"]);
    let unchanged = fixture.ask(Some(&cursor));
    assert_eq!(unchanged["outcome"], "unchanged", "{unchanged}");
    assert!(unchanged["entries"].as_array().unwrap().is_empty());
    assert_eq!(unchanged["cursor"], cursor);

    fixture.write_transcript(&["Fix the build", "Done.", "And the tests", "They pass."]);
    fixture.report(AgentRuntimeActivity::Waiting, true);
    let completed = fixture.ask(Some(&cursor));
    assert_eq!(completed["outcome"], "transcript", "{completed}");
    assert_eq!(
        texts(&completed),
        ["Fix the build", "Done.", "And the tests", "They pass."]
    );
    assert_eq!(
        completed["cursor"]["turn_completed_count"]
            .as_u64()
            .unwrap(),
        cursor["turn_completed_count"].as_u64().unwrap() + 1
    );
}

/// A server agent's tool calls reach the phone between the messages they
/// were made between, by name and state only, as a paired computer's do
/// (#2015): in a whole read and in what a working agent appends. What a call
/// ran and what it gave back stay on the server.
#[test]
fn a_server_agents_tool_calls_cross_by_name_and_state_only() {
    let fixture = AgentFixture::start();
    fixture.write_records(&[
        serde_json::json!({ "type": "user", "message": { "content": "Fix the build" } }),
        serde_json::json!({ "type": "assistant", "message": { "content": [
            { "type": "tool_use", "id": "toolu_1", "name": "Bash",
              "input": { "command": "cat /srv/project/.env.secret" } }
        ] } }),
        serde_json::json!({ "type": "user", "message": { "content": [
            { "type": "tool_result", "tool_use_id": "toolu_1", "is_error": true,
              "content": "cat: no such file or directory" }
        ] } }),
        agent_record("The env file is missing."),
    ]);
    fixture.report(AgentRuntimeActivity::Working, false);
    let whole = fixture.ask(None);
    assert_eq!(whole["outcome"], "transcript", "{whole}");
    assert_eq!(texts(&whole), ["Fix the build", "The env file is missing."]);
    assert_eq!(
        whole["tools"],
        serde_json::json!([
            { "after_entries": 1, "id": "toolu_1", "name": "Bash", "state": "failed" }
        ]),
        "{whole}"
    );

    fixture.append_records(&[serde_json::json!({
        "type": "assistant",
        "message": { "content": [{
            "type": "tool_use", "id": "toolu_2", "name": "Read",
            "input": { "file_path": "/srv/project/build.log" }
        }] }
    })]);
    let appended = fixture.ask(Some(&whole["cursor"]));
    assert_eq!(appended["outcome"], "appended", "{appended}");
    assert!(appended["entries"].as_array().unwrap().is_empty());
    assert_eq!(
        appended["tools"],
        serde_json::json!([
            { "after_entries": 0, "id": "toolu_2", "name": "Read", "state": "running" }
        ]),
        "{appended}"
    );

    // The call's result appended alone ends it, and its output stays here.
    fixture.append_records(&[serde_json::json!({
        "type": "user",
        "message": { "content": [{
            "type": "tool_result", "tool_use_id": "toolu_2",
            "content": "linker: cannot find -lssl"
        }] }
    })]);
    let ended = fixture.ask(Some(&appended["cursor"]));
    assert_eq!(ended["outcome"], "appended", "{ended}");
    assert!(ended["entries"].as_array().unwrap().is_empty());
    assert!(ended.get("tools").is_none(), "{ended}");
    assert_eq!(
        ended["tool_results"],
        serde_json::json!([{ "id": "toolu_2", "state": "completed" }]),
        "{ended}"
    );

    for answer in [&whole, &appended, &ended] {
        let sent = answer.to_string();
        for kept in [".env.secret", "no such file", "build.log", "-lssl"] {
            assert!(!sent.contains(kept), "{kept} crossed: {sent}");
        }
    }
}

#[test]
fn a_moved_process_an_unknown_session_and_a_shell_are_refused_by_name() {
    let fixture = AgentFixture::start();
    let mut moved = fixture.fence();
    moved.terminal_epoch = "a-replaced-provider-process".into();
    let answer = fixture.ask_for(&moved, None);
    assert_eq!(answer["outcome"], "refused");
    assert_eq!(answer["code"], "identity_changed", "{answer}");

    let mut missing = fixture.fence();
    missing.session_id = "no-such-session".into();
    let answer = fixture.ask_for(&missing, None);
    assert_eq!(answer["code"], "session_not_found", "{answer}");

    // A shell has no conversation to read.
    let shell = Fixture::start();
    let answer = gateway_request(
        &shell.discovery_root,
        serde_json::json!({
            "gateway_request_version": 12,
            "request": { "conversation_transcript": { "expected_fence": shell.fence() } },
        }),
    );
    assert_eq!(answer["code"], "unsupported_runtime", "{answer}");
}

#[test]
fn a_missing_transcript_is_named_and_a_pinned_gateway_keeps_its_scope() {
    let fixture = AgentFixture::start();
    std::fs::remove_dir_all(fixture.home().join(".dure")).unwrap();
    let answer = fixture.ask(None);
    assert_eq!(answer["code"], "transcript_unavailable", "{answer}");

    let mut child = Command::new(env!("CARGO_BIN_EXE_hmux"))
        .arg("--discovery-root")
        .arg(&fixture.discovery_root)
        .args(["mobile-gateway", "--session", "another-session"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            &hmux_ssh_transport::conversation::transcript_request(
                &hmux_ssh_transport::conversation::ConversationTranscriptRequest::<
                    serde_json::Value,
                > {
                    expected_fence: fixture.fence(),
                    limit: None,
                    after: None,
                },
            )
            .unwrap(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(
        catalog_documents(&output.stdout)[0]["body"]["payload"]["code"],
        "authorization_denied"
    );
}
