//! The backend's phone hub serving a paired phone from real Hmux sessions,
//! with no desktop app running.

use super::*;
use dure_hub_protocol::conversation::{
    AgentPromptState, HubAgentPromptResult, HubConversationTranscriptResult, TranscriptOutcome,
};
use dure_hub_protocol::hello::HubRequest;
use dure_phone_hub::test_phone;
use serde::de::DeserializeOwned;
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// With no app running, a phone paired with the backend's hub lists this
/// box's agent, reads its conversation, sends it a prompt and answers its
/// approval, through a real relay to a real Hmux Host. The provider is a
/// fixture that records the bytes typed into its terminal, so the test sees
/// what reached it. The phone names the approval by the Host's attention id,
/// as a push about it does.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn phone_hub_serves_a_phone_from_real_hmux_with_no_app() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let typed = root.path().join("typed-into-claude");
    write_fixture_executable(
        root.path().join("claude-fixture"),
        format!(
            "#!/bin/sh\nstty raw -echo\nexec cat > '{}'\n",
            typed.display()
        ),
    );
    let home = root.path().join("home");
    write_claude_conversation(
        &home.join(format!(".claude/projects/-repo/{CONVERSATION}.jsonl")),
        "Fix the menu",
        "The menu is fixed.",
    );
    let hmux = RealHmux::install(root, &mut state);
    let source = launch_provider(
        &state,
        &hmux,
        "phone-hub-agent",
        "claude",
        Some(CONVERSATION),
    )
    .await;
    state_reporter::report_conversation(
        &hmux,
        &source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );

    // The backend's DURE_HOME, which holds its database, always exists.
    let dure_home = hmux.root.join("dure-home");
    fs::create_dir(&dure_home).unwrap();
    let hub = crate::phone_hub::PhoneHubService::new(
        &dure_home,
        state.hmux_identity.clone(),
        dure_agent_transcripts::TranscriptLocations {
            roots: dure_provider_profile::transcript::ProviderStateRoots {
                claude_projects: home.join(".claude/projects"),
                codex_sessions: home.join(".codex/sessions"),
                pi_sessions: None,
            },
            home: None,
        },
        dure_phone_hub::push::PushService::new(None),
    );
    hub.host().await.unwrap();
    let relay = relay();
    operation(
        &hub,
        "phone_hub.enable",
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    wait_registered(&hub).await;
    let phone = Phone(
        operation(
            &hub,
            "phone_hub.pair",
            json!({ "schemaVersion": 1, "label": "phone" }),
        )
        .await,
    );

    // List: the agent is this box's, and offers a chat and approval answers.
    let catalog = tokio::task::spawn_blocking({
        let phone = phone.clone();
        move || phone.catalog()
    })
    .await
    .unwrap();
    let entry = catalog
        .sessions
        .iter()
        .find(|entry| entry.session_id == source.session_id)
        .expect("the phone lists the agent with no app running");
    assert_eq!(entry.box_id, dure_phone_hub::host::THIS_BOX_ID);
    assert_eq!(entry.provider_id, "claude");
    assert_eq!(entry.terminal_epoch, source.terminal_epoch);
    assert!(entry.conversation && entry.approval_answer);

    // Read: the conversation the Host reported, from its transcript.
    let transcript: HubConversationTranscriptResult = phone
        .ask(HubRequest::ConversationTranscriptV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            limit: Some(50),
            after: None,
        })
        .await;
    assert_eq!(
        transcript.outcome,
        TranscriptOutcome::Transcript,
        "{transcript:?}"
    );
    assert_eq!(transcript.conversation_id.as_deref(), Some(CONVERSATION));
    assert_eq!(transcript.entries.len(), 2);
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("The menu is fixed.")
    );

    // Send: the prompt reaches the provider's terminal.
    let sent: HubAgentPromptResult = phone
        .ask(HubRequest::AgentPromptV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            text: "Run the tests again".into(),
            expected_terminal_epoch: entry.terminal_epoch.clone(),
            expected_conversation_id: Some(CONVERSATION.into()),
        })
        .await;
    assert_eq!(sent.state, AgentPromptState::WrittenToPty, "{sent:?}");
    let after_prompt = wait_typed(&typed, |bytes| {
        String::from_utf8_lossy(bytes).contains("Run the tests again")
    });

    // Approve: the approval the Host names, answered with Claude's key.
    state_reporter::report_approval(
        &hmux,
        &source,
        CONVERSATION,
        hmux_client::AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "cargo test".into(),
            choices: vec![
                hmux_client::AgentApprovalChoice::Approve,
                hmux_client::AgentApprovalChoice::ApproveAlways,
                hmux_client::AgentApprovalChoice::Deny,
            ],
        },
    );
    let attention_id = hmux_client::inspect_local_session(
        &hmux_client::LocalSessionCatalog::new(&hmux.discovery),
        hmux.session(&source),
    )
    .agent_runtime_state
    .and_then(|runtime| runtime.attention_id)
    .expect("the Host names the approval it projects");
    let answered: HubAgentPromptResult = phone
        .ask(HubRequest::AgentApprovalAnswerV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            expected_terminal_epoch: entry.terminal_epoch.clone(),
            attention_id,
            choice: "approve".into(),
        })
        .await;
    assert_eq!(
        answered.state,
        AgentPromptState::WrittenToPty,
        "{answered:?}"
    );
    wait_typed(&typed, |bytes| {
        bytes.len() > after_prompt.len() && bytes[after_prompt.len()..] == *b"1"
    });

    operation(&hub, "phone_hub.disable", json!({ "schemaVersion": 1 })).await;
    hub.shutdown().await;
    hmux.stop(&source);
}

/// A paired phone, from the pair operation's answer.
#[derive(Clone)]
struct Phone(Value);

impl Phone {
    fn field(&self, name: &str) -> &str {
        self.0[name].as_str().unwrap()
    }

    fn connect(&self, request: HubRequest) -> test_phone::PhoneStream {
        let (_, stream) = test_phone::ask(
            self.field("relayEndpoint"),
            self.field("serverId"),
            self.field("fingerprint"),
            self.field("token"),
            request,
        )
        .expect("the hub accepts the paired phone");
        stream
    }

    fn catalog(&self) -> dure_hub_protocol::catalog::HubCatalog {
        dure_hub_protocol::catalog::read(&mut self.connect(HubRequest::Catalog)).unwrap()
    }

    async fn ask<T: DeserializeOwned + Send + 'static>(&self, request: HubRequest) -> T {
        let phone = self.clone();
        tokio::task::spawn_blocking(move || {
            test_phone::answer(&mut phone.connect(request)).unwrap()
        })
        .await
        .unwrap()
    }
}

/// A real relay on loopback.
fn relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(dure_relay::Relay::new());
    std::thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

async fn operation(hub: &crate::phone_hub::PhoneHubService, name: &str, body: Value) -> Value {
    hub.dispatch(name, &body)
        .await
        .unwrap_or_else(|error| panic!("{name}: {}", error.code))
}

async fn wait_registered(hub: &crate::phone_hub::PhoneHubService) {
    for _ in 0..200 {
        let status = operation(hub, "phone_hub.status", json!({ "schemaVersion": 1 })).await;
        if status["relay"]["registered"] == true {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the hub never registered with the relay");
}

/// What the provider fixture has recorded, once `arrived` holds.
fn wait_typed(path: &Path, arrived: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let bytes = fs::read(path).unwrap_or_default();
        if arrived(&bytes) {
            return bytes;
        }
        assert!(
            Instant::now() < deadline,
            "the provider never received it: {:?}",
            String::from_utf8_lossy(&bytes)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn write_claude_conversation(path: &Path, prompt: &str, answer: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let records = [
        json!({ "type": "user", "message": { "role": "user", "content": prompt } }),
        json!({ "type": "assistant", "message": { "role": "assistant", "stop_reason": "end_turn", "content": [{ "type": "text", "text": answer }] } }),
    ];
    fs::write(
        path,
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}
