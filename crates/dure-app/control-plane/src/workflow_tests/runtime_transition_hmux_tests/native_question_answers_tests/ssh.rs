//! The desktop's SSH profile reaches the backend that holds the terminal.
//! Let the gateway lose a reply only after the backend has answered.
use super::*;
use dure_backend_client::{
    PERSISTENT_CAPABILITY, PersistentConnection, RuntimeConfig, SSH_GATEWAY_CAPABILITY,
    parse_response, request_id, required_capabilities, selected_profile, serialize_request,
    test_support::{
        remote_machine, remote_profile, sshd, write_catalog, write_ssh_reference_fixture,
    },
};
use hmux_session_protocol::{AgentQuestionAnswer, AgentQuestionWaitOutcome};

const OPERATION: &str = "agent_runtime.native.answer_questions";
const CAPABILITY: &str = "agent_runtime.native.answer_questions.v1";

fn server(
    root: &Path,
    mut state: ServiceState,
    lose_reply: bool,
) -> (sshd::Machine, tokio::task::JoinHandle<()>) {
    let backend = root.join("backend");
    dure_private_files::create_private_directory(&backend).unwrap();
    state.canonical_descriptor_path = backend.join("control-plane.json");
    make_fixture_mutation_authority(&mut state);
    let socket = state.descriptor.socket_path.clone();
    let mut profile = remote_profile("remote-a", true);
    profile["expected"]["backendId"] = json!(state.descriptor.backend_id);
    profile["expected"]["generation"] = json!(state.descriptor.generation);
    profile["expected"]["capabilities"] =
        json!([PERSISTENT_CAPABILITY, SSH_GATEWAY_CAPABILITY, CAPABILITY]);
    let serving = goal_provider_smoke::serve(Arc::new(state), &socket);
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();

    let files = write_ssh_reference_fixture(root);
    let program = std::env::var("DURE_QA_CONTROL_PLANE_BIN").expect("a built control plane");
    let machine = remote_machine(root, &program, lose_reply);
    fs::copy(root.join("client_key"), &files["__IDENTITY_A__"]).unwrap();
    fs::write(
        &files["__KNOWN_HOSTS_A__"],
        format!("[127.0.0.1]:{} {}\n", machine.port, machine.host_key),
    )
    .unwrap();
    profile["transport"] = json!({
        "kind": "ssh", "host": "127.0.0.1", "port": machine.port, "user": sshd::current_username(),
        "endpoint": { "kind": "unix_socket", "path": socket }
    });
    write_catalog(root, profile);
    (machine, serving)
}

async fn send(root: &Path, body: Value) -> Result<Value, String> {
    let config = RuntimeConfig::default();
    let selected = selected_profile(root, &config, Some("remote-a")).unwrap();
    let required = required_capabilities(&selected, CAPABILITY).unwrap();
    let id = request_id().unwrap();
    let request = serialize_request(&selected, &id, OPERATION, &body, &required, None).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut connection = PersistentConnection::connect(&selected, &config, deadline)
        .await
        .unwrap();
    let reply = connection.exchange(&request, deadline).await;
    connection.close().await;
    reply
        .map_err(|error| {
            error
                .unconfirmed_ssh_answer(&selected, OPERATION)
                .unwrap_or(error)
        })
        .and_then(|frame| parse_response(&frame, &id, &selected, &required))
        .map(|response| response.result)
        .map_err(|error| error.code)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux, sshd and DURE_QA_CONTROL_PLANE_BIN; run scripts/qa/hmux-control-plane-smoke.mjs"]
async fn native_question_answers_over_ssh_reach_the_hook_once_even_if_the_reply_is_lost() {
    for lose_reply in [false, true] {
        let asking = asking(&[json!({
            "question": "Which checks?", "header": "Checks", "multiSelect": true,
            "options": [{"label": "Lint"}, {"label": "Tests"}, {"label": "Types"}],
        })])
        .await;
        let hook = waiting_hook(&asking);
        let body = json!({
            "schemaVersion": 1, "agentId": "agent-asking", "expectedSelectionRevision": 1,
            "expectedTerminalEpoch": asking.source.terminal_epoch, "attentionId": asking.attention_id,
            "answers": [
                { "question": "Which database?", "labels": ["SQLite"] },
                { "question": "Which checks?", "labels": ["Lint", "Types"], "ownWords": " and the docs " }
            ]
        });
        let receipt = asking.receipt("handed_over");
        let lab = crate::fixture_files::private_root();
        let root = lab.path();
        let (machine, serving) = server(root, asking.state, lose_reply);
        let result = send(root, body.clone()).await;
        if lose_reply {
            assert_eq!(
                result,
                Err("agent_runtime_native_answer_unconfirmed".into())
            );
        } else {
            assert_eq!(result, Ok(receipt));
            let mut second = body;
            second["answers"][0]["labels"] = json!(["PostgreSQL"]);
            assert_eq!(
                send(root, second).await,
                Err("agent_runtime_native_already_answered".into())
            );
        }
        assert_eq!(
            machine.logins().lines().count(),
            if lose_reply { 1 } else { 2 }
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while !hook.is_finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the hook received the answers");
        assert_eq!(
            hook.join().unwrap().unwrap(),
            AgentQuestionWaitOutcome::Answered {
                answers: vec![
                    AgentQuestionAnswer {
                        question: "Which database?".into(),
                        labels: vec!["SQLite".into()],
                        own_words: None
                    },
                    AgentQuestionAnswer {
                        question: "Which checks?".into(),
                        labels: vec!["Lint".into(), "Types".into()],
                        own_words: Some(" and the docs ".into())
                    },
                ],
            }
        );
        assert!(
            fs::read(asking.typed).unwrap().is_empty(),
            "answers are no keys"
        );
        serving.abort();
        asking.hmux.stop(&asking.source);
    }
}
