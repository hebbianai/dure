//! The phone's Chat for an agent on this server: `conversation_transcript`
//! and `conversation_image` served by the real gateway binary for a real
//! managed Host, reading the provider transcript from a disposable home.

use super::*;
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, ManagedAgentStateReporter,
    ManagedAttachRequest, ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper,
    ManagedStopRequest, PermissionMode, ProviderConversationIdentitySeed,
};

const SESSION: &str = "conversation-session";
const WORKSPACE: &str = "conversation-workspace";
const CONVERSATION: &str = "0b9c3c8e-7a51-4d4f-9a3e-5f0c2f3b1d01";
/// A synthetic PNG: its signature and the header of a 960 × 540 image.
const PNG_960_540: &str = "iVBORw0KGgoAAAANSUhEUgAAA8AAAAIcCAYAAAA=";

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

    /// Write the transcript, one record a line, and say where each starts.
    fn write_records(&self, records: &[serde_json::Value]) -> Vec<u64> {
        let path = self
            .home()
            .join(".dure/accounts/claude-work/projects/-srv-project")
            .join(format!("{CONVERSATION}.jsonl"));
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

    fn image_request(&self, conversation: &str, record: u64, index: u32) -> serde_json::Value {
        serde_json::json!({
            "gateway_request_version": 13,
            "request": { "conversation_image": {
                "expected_fence": self.fence(),
                "expected_conversation_id": conversation,
                "record": record,
                "index": index,
            } },
        })
    }

    fn ask_image(&self, conversation: &str, record: u64, index: u32) -> serde_json::Value {
        self.request(self.image_request(conversation, record, index))
    }

    fn request(&self, document: serde_json::Value) -> serde_json::Value {
        let home = self.home();
        gateway_request_with_environment(&self.discovery_root, document, &self.environment(&home))
    }

    /// The disposable home. The provider overrides are blanked so this
    /// process's own state root cannot answer for it.
    fn environment<'a>(&self, home: &'a Path) -> [(&'static str, &'a Path); 3] {
        [
            ("HOME", home),
            ("CLAUDE_CONFIG_DIR", Path::new("")),
            ("CODEX_HOME", Path::new("")),
        ]
    }

    fn ask(&self, after: Option<&serde_json::Value>) -> serde_json::Value {
        self.ask_for(&self.fence(), after)
    }

    fn report(&self, activity: AgentRuntimeActivity, turn_completed: bool) {
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        ManagedAgentStateReporter::new(runtime_executable(), &cwd)
            .with_discovery_root(&self.discovery_root)
            .report_agent_state(
                ManagedAttachRequest::new(SESSION, WORKSPACE).unwrap(),
                AgentStateReport {
                    approval_request: None,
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
                    startup_gate: None,
                    turn_failure: None,
                    resolved_startup_gate: None,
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
        hmux_ssh_transport::conversation::read(&mut encoded.stdout.as_slice(), 1024 * 1024)
            .unwrap();
    assert_eq!(texts(&decoded), ["Fix the build", "Done."]);
}

/// A pasted image is named in the transcript by its place, never its bytes,
/// and read back by that place from the conversation the answer was from.
#[test]
fn a_pasted_image_is_named_by_the_transcript_and_read_by_its_place() {
    let fixture = AgentFixture::start();
    let offsets = fixture.write_records(&[
        serde_json::json!({
            "type": "user",
            "imagePasteIds": [1],
            "message": { "role": "user", "content": [
                { "type": "text", "text": "[Image #1] [Image #9] what is this" },
                { "type": "image", "source": {
                    "type": "base64", "media_type": "image/png", "data": PNG_960_540,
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
        ["[Image #1] [Image #9] what is this", "A chart."]
    );
    assert_eq!(
        answer["entries"][0]["images"],
        serde_json::json!([{
            "record": offsets[0],
            "index": 0,
            "media_type": "image/png",
            "byte_size": 29,
            "width": 960,
            "height": 540,
            "paste_id": 1,
        }])
    );
    assert!(answer["entries"][1].get("images").is_none(), "{answer}");

    let image = fixture.ask_image(CONVERSATION, offsets[0], 0);
    assert_eq!(image["hub_conversation_version"], 1, "{image}");
    assert_eq!(image["outcome"], "image", "{image}");
    assert_eq!(image["media_type"], "image/png");
    assert_eq!(image["data_b64"], PNG_960_540);

    // The shared native reader decodes the real gateway's image answer.
    let home = fixture.home();
    let encoded = gateway_request_output_with_environment(
        &fixture.discovery_root,
        fixture.image_request(CONVERSATION, offsets[0], 0),
        &fixture.environment(&home),
    );
    let decoded: serde_json::Value = hmux_ssh_transport::conversation::read(
        &mut encoded.stdout.as_slice(),
        dure_hub_protocol::conversation::MAX_IMAGE_RESULT_BYTES,
    )
    .unwrap();
    assert_eq!(decoded, image);

    // No image there.
    let past = fixture.ask_image(CONVERSATION, offsets[0], 1);
    assert_eq!(past["outcome"], "unavailable", "{past}");
    // Not the person's message, or not where a record starts.
    for record in [offsets[1], offsets[0] + 1] {
        let refused = fixture.ask_image(CONVERSATION, record, 0);
        assert_eq!(refused["code"], "transcript_unavailable", "{refused}");
        assert!(refused.get("data_b64").is_none());
    }
    // Another conversation's place is not read.
    let moved = fixture.ask_image("4f1c2d3e-0000-4000-8000-000000000000", offsets[0], 0);
    assert_eq!(moved["code"], "identity_changed", "{moved}");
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
