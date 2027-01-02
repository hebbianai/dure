//! Hmux owns this process and Pi's RPC pipes across control-plane connections,
//! as [`crate::stdio_connection_driver`] runs it. Pi owns session entries;
//! disconnected notifications need no second journal.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;

use serde_json::{Value, json};

use crate::stdio_connection_driver::{
    Admission, Error, Output, PromptReceipts, Relay, prompt_digest,
};

const MAX_REQUESTS: usize = 256;
mod quiet;

struct Route {
    connection: u64,
    id: Value,
    method: String,
    prompt_key: Option<String>,
}

#[derive(Default)]
struct State {
    serial: u64,
    connection: u64,
    routes: BTreeMap<String, Route>,
    prompts: PromptReceipts,
    pending_ui: BTreeMap<String, Value>,
    shells: BTreeSet<String>,
    shell: quiet::Shell,
}

impl State {
    fn request_id(&mut self) -> Result<String, Error> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or("Pi request ID exhausted")?;
        Ok(format!("dure-{}", self.serial))
    }
}

pub async fn run_from_arguments(
    arguments: impl Iterator<Item = OsString>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    crate::stdio_connection_driver::run("Pi", arguments, State::default()).await
}

fn refusal(id: Value, reason: &str) -> Output {
    Output::Client(json!({"jsonrpc":"2.0", "id":id, "error":{"code":-32000,"message":reason}}))
}

fn changed() -> Output {
    Output::Client(json!({"jsonrpc":"2.0","method":"pi/changed","params":{}}))
}

impl Relay for State {
    async fn next_update(&mut self, pid: u32) -> Output {
        if self.shells.is_empty() || !self.pending_ui.is_empty() {
            return std::future::pending().await;
        }
        self.shell.changed(pid).await;
        changed()
    }

    fn connect(&mut self) {
        self.connection += 1;
    }

    fn on_client(&mut self, request: Value) -> Result<Vec<Output>, Error> {
        let id = request.get("id").cloned().ok_or("Pi request ID missing")?;
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .ok_or("Pi method missing")?;
        let mut params = request
            .get("params")
            .and_then(Value::as_object)
            .cloned()
            .ok_or("Pi parameters missing")?;
        if method == "prompt_status" {
            let key = params
                .get("clientMessageId")
                .and_then(Value::as_str)
                .ok_or("Pi client message ID missing")?;
            let status = match self.prompts.get(key) {
                None => "missing",
                Some(None) => "pending",
                Some(Some(response)) if response.get("error").is_some() => "rejected",
                Some(Some(_)) => "accepted",
            };
            return Ok(vec![Output::Client(
                json!({"jsonrpc":"2.0","id":id,"result":{"status":status}}),
            )]);
        }
        if method == "extension_ui_response" {
            let key = params
                .get("id")
                .and_then(Value::as_str)
                .ok_or("Pi question ID missing")?
                .to_owned();
            if !self.pending_ui.contains_key(&key) {
                return Ok(vec![refusal(id, "Pi question is no longer pending")]);
            }
            params.insert("type".into(), json!(method));
            self.pending_ui.remove(&key);
            return Ok(vec![
                Output::Agent(Value::Object(params)),
                Output::Client(json!({"jsonrpc":"2.0","id":id,"result":{}})),
            ]);
        }
        if !matches!(
            method,
            "get_state"
                | "get_entries"
                | "get_available_models"
                | "get_available_thinking_levels"
                | "prompt"
                | "abort"
        ) {
            return Ok(vec![refusal(
                id,
                "Pi operation is outside this managed session contract",
            )]);
        }
        let prompt_key = if method == "prompt" {
            let key = params
                .remove("clientMessageId")
                .and_then(|value| value.as_str().map(str::to_owned))
                .ok_or("Pi client message ID missing")?;
            let digest = prompt_digest(&params);
            match self.prompts.admission(&key, &digest) {
                Admission::New => {}
                Admission::Conflict => return Ok(vec![refusal(id, "Pi prompt identity conflict")]),
                Admission::Answered(mut result) => {
                    result["id"] = id;
                    return Ok(vec![Output::Client(result)]);
                }
                Admission::Pending => {
                    return Ok(vec![refusal(id, "Pi prompt acceptance is still pending")]);
                }
                Admission::Busy => return Ok(vec![refusal(id, "Pi prompt admission unavailable")]),
            }
            self.prompts.insert(key.clone(), digest);
            Some(key)
        } else {
            None
        };
        if self.routes.len() >= MAX_REQUESTS {
            return Err("Pi request capacity exceeded".into());
        }
        let upstream_id = self.request_id()?;
        params.insert("id".into(), json!(upstream_id));
        params.insert("type".into(), json!(method));
        self.routes.insert(
            upstream_id,
            Route {
                connection: self.connection,
                id,
                method: method.into(),
                prompt_key,
            },
        );
        Ok(vec![Output::Agent(Value::Object(params))])
    }

    fn on_agent(&mut self, message: Value) -> Result<Vec<Output>, Error> {
        match message.get("type").and_then(Value::as_str) {
            Some("response") => {
                let id = message
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Pi response ID missing")?;
                let route = self.routes.remove(id).ok_or("Pi response has no request")?;
                if message.get("command").and_then(Value::as_str) != Some(&route.method) {
                    return Err("Pi response command mismatch".into());
                }
                let mut result = if message.get("success") == Some(&Value::Bool(true)) {
                    json!({"jsonrpc":"2.0","id":route.id,"result":message.get("data").cloned().unwrap_or(json!({}))})
                } else {
                    json!({"jsonrpc":"2.0","id":route.id,"error":{"code":-32000,"message":message.get("error").and_then(Value::as_str).unwrap_or("Pi command failed")}})
                };
                if route.method == "get_state" && result.get("result").is_some() {
                    result["result"]["quietSinceMs"] = json!(self.shell.since_ms);
                    result["result"]["pendingPrompt"] = json!(self.prompts.pending());
                    result["result"]["pendingUi"] =
                        json!(self.pending_ui.values().collect::<Vec<_>>());
                }
                if let Some(key) = route.prompt_key {
                    self.prompts.answer(&key, result.clone());
                }
                if route.connection == self.connection {
                    return Ok(vec![Output::Client(result)]);
                }
                Ok(Vec::new())
            }
            Some("extension_ui_request") => {
                if matches!(
                    message.get("method").and_then(Value::as_str),
                    Some("select" | "confirm" | "input" | "editor")
                ) {
                    self.shell = Default::default();
                    if self.pending_ui.len() >= MAX_REQUESTS {
                        return Err("Pi question capacity exceeded".into());
                    }
                    let id = message
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or("Pi question ID missing")?;
                    self.pending_ui.insert(id.into(), message.clone());
                }
                Ok(vec![changed()])
            }
            Some(
                event @ ("tool_execution_start"
                | "tool_execution_end"
                | "tool_execution_update"
                | "message_update"
                | "message_end"),
            ) => {
                // Pi 0.85.1 announces starts *before* approval. The shell's
                // first update is empty and comes from execute(). Parallel
                // tools can finish in either order. Keep only active IDs.
                if let Some(id) = message["toolCallId"].as_str() {
                    if event == "tool_execution_end" {
                        self.shells.remove(id);
                    } else if event == "tool_execution_update"
                        && matches!(message["toolName"].as_str(), Some("bash" | "powershell"))
                        && !id.is_empty()
                        && id.len() <= 512
                        && self.shells.len() < MAX_REQUESTS
                    {
                        self.shells.insert(id.to_owned());
                    }
                }
                let visible = std::mem::take(&mut self.shell).since_ms.is_some();
                if !visible && matches!(event, "tool_execution_update" | "message_update") {
                    return Ok(Vec::new());
                }
                Ok(vec![changed()])
            }
            Some(
                "agent_settled" | "agent_start" | "agent_end" | "compaction_start"
                | "compaction_end",
            ) => {
                self.shells.clear();
                self.shell = Default::default();
                if message["type"] == "agent_settled" {
                    self.pending_ui.clear();
                }
                Ok(vec![changed()])
            }
            Some(_) => Ok(Vec::new()),
            None => Err("Pi event type missing".into()),
        }
    }
}

#[cfg(test)]
#[test]
fn compaction_edges_wake_the_pi_session_without_a_message() {
    let mut relay = State::default();
    // @earendil-works/pi-coding-agent 0.85.1, AgentSession.compact (aborted).
    for event in [
        json!({"type":"compaction_start","reason":"manual"}),
        json!({"type":"compaction_end","reason":"manual","aborted":true,"willRetry":false}),
    ] {
        let output = relay.on_agent(event).unwrap();
        assert!(matches!(&output[..],[Output::Client(message)] if message["method"]=="pi/changed"));
    }
}
