use super::driver::*;
use crate::codex_connection_driver_protocol::THREAD_ATTACH_METHOD;
use crate::fixture_stream::accepted;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio_tungstenite::accept_async_with_config;
use tokio_tungstenite::tungstenite::Message;

/// A backend update reattaches a Chat whose Codex started its thread. The
/// backend reopens the thread with its history left to pages, which Codex
/// answers for a thread it runs. The driver's attach refreshed such a thread
/// with every turn in one message, which a long thread carried past what the
/// driver reads: the driver ended, and its Codex with it, in the middle of a
/// turn (#3099). Before the thread's first turn Codex has nothing to resume,
/// and the driver answers with the start it holds. Any other refusal fails
/// the attach rather than going through the driver.
#[tokio::test]
#[cfg_attr(windows, ignore = "Codex isn't supported on Windows yet (#1954)")]
async fn a_reattached_chat_leaves_its_started_threads_history_to_pages() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::codex_connection_driver_protocol::thread_attach_params;
    use crate::json_rpc_socket_client::JsonRpcSocketClient;
    use crate::managed_provider_connection::AttachLogin;
    use crate::provider_turn_settings::ProviderTurnSettings;
    use crate::timeline_bridge_test_support::conversation_fixture;

    let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
    let upstream_path = crate::fixture_stream::endpoint(temporary.path(), "upstream.sock");
    let endpoint = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
    let cwd = temporary.path().to_string_lossy().into_owned();
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let refusing = Arc::new(AtomicBool::new(false));
    let listener = bind_endpoint(&upstream_path).unwrap();
    let server = {
        let (asked, refusing, cwd) = (Arc::clone(&asked), Arc::clone(&refusing), cwd.clone());
        tokio::spawn(async move {
            let stream = accepted(&listener).await;
            let mut socket = accept_async_with_config(stream, Some(websocket_configuration()))
                .await
                .unwrap();
            let mut saved = false;
            while let Some(Ok(message)) = socket.next().await {
                let message = message_json(message).unwrap();
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let method = message["method"].as_str().unwrap_or_default();
                let params = &message["params"];
                let thread = json!({ "id": "thread-history", "turns": [] });
                let result = match method {
                    "initialize" => json!({ "userAgent": "structured-driver-fixture" }),
                    "account/read" => json!({ "account": { "type": "apiKey" } }),
                    "config/read" => json!({ "config": {} }),
                    "thread/start" => json!({ "thread": thread, "cwd": cwd }),
                    "thread/resume" if refusing.load(Ordering::SeqCst) => json!(null),
                    "thread/resume" if saved => json!({
                        "thread": thread,
                        "cwd": cwd,
                        "turnsBackwardsCursor": "turn-1",
                    }),
                    "thread/resume" => json!(null),
                    "thread/read" => json!({ "thread": thread }),
                    "thread/turns/list" => json!({ "data": [], "nextCursor": null }),
                    "turn/start" => {
                        saved = true;
                        json!({ "turn": { "id": "turn-1", "status": "inProgress", "items": [] } })
                    }
                    _ => json!(null),
                };
                if matches!(method, "thread/start" | "thread/resume" | "thread/read") {
                    asked.lock().unwrap().push(format!(
                        "{method} excludeTurns={} includeTurns={}",
                        params["excludeTurns"], params["includeTurns"],
                    ));
                }
                let reply = if result.is_null() {
                    let refused = match method {
                        "thread/resume" if refusing.load(Ordering::SeqCst) => {
                            "thread-history is being archived"
                        }
                        "thread/resume" => "no rollout found for thread id thread-history",
                        _ => "unavailable",
                    };
                    json!({ "id": id, "error": { "code": -32600, "message": refused } })
                } else {
                    json!({ "id": id, "result": result })
                };
                socket
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
        })
    };
    let mut child = Command::new(crate::fixture_programs::UNTIL_INPUT_ENDS)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = child.stdin.take().unwrap();
    let options = DriverOptions {
        endpoint: endpoint.clone(),
        upstream: upstream_path,
        executable: PathBuf::from(crate::fixture_programs::UNTIL_INPUT_ENDS),
        arguments: Vec::new(),
    };
    let driver = tokio::spawn(async move { run_driver(&options, &mut child).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !endpoint.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    // As an earlier backend: it starts the thread through the driver.
    let earlier = async |method: &str, params: Value| {
        let (client, incoming) = JsonRpcSocketClient::connect(&endpoint, Default::default())
            .await
            .unwrap();
        client.request("initialize", json!({})).await.unwrap();
        client.notify("initialized", json!({})).await.unwrap();
        client.request(method, params).await.unwrap();
        client.detach();
        drop((client, incoming));
    };
    earlier(
        THREAD_ATTACH_METHOD,
        thread_attach_params("thread/start", json!({ "cwd": cwd })),
    )
    .await;
    let settings =
        ProviderTurnSettings::new(dure_app::ProviderPermissionModeV1::Default, None, None);
    let reattach = async || {
        let attached = crate::codex_structured_connection::attach(
            &binding,
            &endpoint,
            temporary.path(),
            AttachLogin::Serves {
                home: None,
                running: true,
            },
            &settings,
            Arc::clone(&service),
        )
        .await?;
        if let Some(detach) = attached.connection.detach() {
            detach.await;
        }
        attached.handler.abort();
        Ok::<_, crate::structured_provider_runtime::StructuredProviderRuntimeErrorV1>(())
    };

    reattach().await.unwrap();
    earlier(
        "turn/start",
        json!({ "threadId": "thread-history", "input": [] }),
    )
    .await;
    reattach().await.unwrap();
    refusing.store(true, Ordering::SeqCst);
    let refused = reattach().await.unwrap_err();

    assert!(!driver.is_finished(), "the driver keeps running");
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "thread/start excludeTurns=null includeTurns=null",
            // Before its first turn: nothing to resume, and the driver
            // answers with the start it holds.
            "thread/resume excludeTurns=true includeTurns=null",
            "thread/resume excludeTurns=true includeTurns=null",
            // Refused for another reason: no second ask through the driver,
            // which would read the whole thread.
            "thread/resume excludeTurns=true includeTurns=null",
        ],
    );
    assert_eq!(
        refused.detail.as_deref(),
        Some("thread/resume: thread-history is being archived"),
    );
    drop(input);
    driver.abort();
    server.abort();
}
