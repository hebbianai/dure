//! The process a line-protocol connection driver runs, for Pi and for agents
//! that speak the Agent Client Protocol (#1925). Hmux owns it. It starts the
//! agent and owns its stdio, where each side writes one JSON message per
//! line, and serves one control-plane connection at a time over a private
//! endpoint as a WebSocket. What a message does is the driver's [`Relay`]'s;
//! this loop only carries messages, and a slow side stops neither the other
//! nor the loop: the agent's output is read while its input is written.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::Stdio;

use dure_backend_client::local_stream::LocalStream;
use dure_provider_adapter::program_files::starting;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};
use tokio_tungstenite::{WebSocketStream, accept_async_with_config};

use crate::structured_provider_runtime::AGENT_ID_ENVIRONMENT_KEY;

/// The largest message either side may send.
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Messages for the agent it has not read yet.
const MAX_QUEUED: usize = 256;
/// Receipts of prompts, the oldest answered making room for the next.
const MAX_PROMPTS: usize = 16_384;

pub(crate) type Error = Box<dyn std::error::Error + Send + Sync>;
type Socket = WebSocketStream<LocalStream>;

/// A message for one side.
#[derive(Debug, PartialEq)]
pub(crate) enum Output {
    Agent(Value),
    Client(Value),
}

/// What a driver keeps between the two sides. A message for the client goes
/// to the connection of the moment, and none is kept while there is none.
pub(crate) trait Relay {
    /// A new client connection, which takes the place of any earlier one.
    fn connect(&mut self);
    /// An error ends the driver, and with it the agent.
    fn on_client(&mut self, message: Value) -> Result<Vec<Output>, Error>;
    fn on_agent(&mut self, message: Value) -> Result<Vec<Output>, Error>;
}

/// Runs `[--account <PROVIDER>] [--secret <VARIABLE>] [--agent <AGENT_ID>]
/// --endpoint <PATH> -- <AGENT> [ARGS...]` until the agent exits. With
/// `--account`, an agent launched on one of `PROVIDER`'s Dure accounts runs on it, as every process
/// Dure starts on the account does
/// (`provider_account_process::apply_account_invocation`). With `--secret`,
/// the agent finds a random secret of this run in `VARIABLE`, such as the
/// password of a server it opens for itself. With `--agent`, the `dure` of the
/// agent's own shell acts for that Dure Agent.
pub(crate) async fn run(
    agent: &str,
    mut arguments: impl Iterator<Item = OsString>,
    mut relay: impl Relay,
) -> Result<(), Error> {
    let mut flag = arguments.next();
    let mut account = None;
    if flag.as_deref() == Some(OsStr::new("--account")) {
        account = Some(
            arguments
                .next()
                .and_then(|provider| provider.into_string().ok())
                .ok_or_else(|| format!("{agent} account provider missing"))?,
        );
        flag = arguments.next();
    }
    let mut secret = None;
    if flag.as_deref() == Some(OsStr::new("--secret")) {
        let variable = arguments
            .next()
            .ok_or_else(|| format!("{agent} secret variable missing"))?;
        secret = Some((variable, random_secret()?));
        flag = arguments.next();
    }
    let mut calling_agent = None;
    if flag.as_deref() == Some(OsStr::new("--agent")) {
        let id = arguments
            .next()
            .ok_or_else(|| format!("{agent} Dure agent ID missing"))?;
        calling_agent = Some((AGENT_ID_ENVIRONMENT_KEY, id));
        flag = arguments.next();
    }
    if flag.as_deref() != Some(OsStr::new("--endpoint")) {
        return Err(format!("{agent} driver requires --endpoint").into());
    }
    let endpoint = PathBuf::from(
        arguments
            .next()
            .ok_or_else(|| format!("{agent} endpoint missing"))?,
    );
    if arguments.next().as_deref() != Some(OsStr::new("--")) {
        return Err(format!("{agent} driver requires an executable delimiter").into());
    }
    let executable = PathBuf::from(
        arguments
            .next()
            .ok_or_else(|| format!("{agent} executable missing"))?,
    );
    if !executable.is_absolute() {
        return Err(format!("{agent} executable must be absolute").into());
    }
    crate::private_driver_socket::validate_socket_target(&endpoint)?;
    let (program, script) = starting(
        &executable,
        hebbian_bounded_process::person_launch::search_path().as_deref(),
    )?;
    let mut command = Command::new(program);
    command.args(script);
    if let Some(provider) = account {
        on_account(&mut command, &provider)?;
    }
    // Chat reads the agent over its stdio, so no hook of a terminal launch
    // that this process inherited reports for it.
    for selection in dure_app::managed_launch_selections_v1() {
        command.env_remove(selection);
    }
    command.envs(secret);
    command.envs(calling_agent);
    let mut child = command
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| format!("{agent} stdin missing"))?;
    let mut output = child
        .stdout
        .take()
        .ok_or_else(|| format!("{agent} stdout missing"))?;
    let listener = crate::private_driver_socket::bind_endpoint(&endpoint)?;
    // The agent's input is written apart from this loop, so an agent that
    // writes while it reads is read meanwhile. One that leaves a write unread
    // for 30 seconds, or 256 messages queued, is stuck.
    let (queue, mut queued) = mpsc::channel::<Vec<u8>>(MAX_QUEUED);
    let mut writer = tokio::spawn(async move {
        while let Some(bytes) = queued.recv().await {
            timeout(Duration::from_secs(30), input.write_all(&bytes)).await??;
        }
        Ok::<(), Error>(())
    });
    let mut socket: Option<Socket> = None;
    let mut line = Vec::new();
    let mut oversized = false;
    let mut chunk = vec![0_u8; 64 * 1024];
    let result: Result<(), Error> = async {
        loop {
            tokio::select! {
                status = child.wait() => {
                    return if status?.success() { Ok(()) } else { Err(format!("{agent} exited unsuccessfully").into()) };
                }
                written = &mut writer => {
                    written??;
                    return Err(format!("{agent} input closed").into());
                }
                accepted = listener.accept(), if socket.is_none() => {
                    let client = accepted?;
                    let config = WebSocketConfig::default().max_message_size(Some(MAX_BYTES)).max_frame_size(Some(MAX_BYTES));
                    let connecting = async {
                        accept_async_with_config(client.check().await.ok()?, Some(config)).await.ok()
                    };
                    if let Ok(Some(connected)) = timeout(Duration::from_secs(5), connecting).await {
                        relay.connect();
                        socket = Some(connected);
                    }
                }
                message = async { socket.as_mut().expect("connected select branch").next().await }, if socket.is_some() => {
                    match message {
                        Some(Ok(Message::Text(text))) => match serde_json::from_str::<Value>(&text) {
                            Ok(message) => {
                                let outputs = relay.on_client(message)?;
                                deliver(&queue, &mut socket, outputs).await?;
                            }
                            // A client that sends something else is gone.
                            Err(_) => socket = None,
                        },
                        Some(Ok(Message::Ping(payload))) => send(&mut socket, Message::Pong(payload)).await,
                        Some(Ok(Message::Pong(_))) => {}
                        _ => socket = None,
                    }
                }
                read = output.read(&mut chunk) => {
                    let count = read?;
                    if count == 0 { return Err(format!("{agent} output closed").into()); }
                    let mut fresh = &chunk[..count];
                    loop {
                        let end = fresh.iter().position(|byte| *byte == b'\n');
                        let piece = &fresh[..end.unwrap_or(fresh.len())];
                        if line.len() + piece.len() > MAX_BYTES {
                            oversized = true;
                            line.clear();
                        } else if !oversized {
                            line.extend_from_slice(piece);
                        }
                        let Some(end) = end else { break };
                        fresh = &fresh[end + 1..];
                        // A line too long to carry, or one that is not a
                        // message, ends neither the agent nor the client.
                        if std::mem::take(&mut oversized) { continue; }
                        let message = serde_json::from_slice::<Value>(&line);
                        line.clear();
                        let Ok(message) = message else { continue };
                        let outputs = relay.on_agent(message)?;
                        deliver(&queue, &mut socket, outputs).await?;
                    }
                }
            }
        }
    }
    .await;
    writer.abort();
    crate::private_driver_socket::cleanup_socket(&endpoint);
    result
}

fn random_secret() -> Result<String, Error> {
    use base64::Engine as _;
    let mut secret = [0_u8; 32];
    getrandom::fill(&mut secret).map_err(|_| "no random secret for the agent")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret))
}

/// Moves `command` onto the account of `provider` that the launch's state
/// environment selects, if any. Hmux keeps only folder variables there, so
/// the account row's other variables are this driver's to add.
fn on_account(command: &mut Command, provider: &str) -> Result<(), Error> {
    let invocation = dure_app::provider_account_invocation_v1(provider)
        .ok_or_else(|| format!("{provider} has no account invocation"))?;
    let variable = invocation.state_variable();
    let values = std::env::var(variable)
        .map(|folder| BTreeMap::from([(variable.to_owned(), folder)]))
        .unwrap_or_default();
    let environment = hmux_client::ProviderStateEnvironment::new(values)?;
    crate::provider_account_process::apply_account_invocation(command, provider, &environment);
    Ok(())
}

async fn deliver(
    queue: &mpsc::Sender<Vec<u8>>,
    socket: &mut Option<Socket>,
    outputs: Vec<Output>,
) -> Result<(), Error> {
    for output in outputs {
        match output {
            Output::Agent(message) => {
                let mut bytes = serde_json::to_vec(&message)?;
                bytes.push(b'\n');
                queue.try_send(bytes).map_err(|error| match error {
                    mpsc::error::TrySendError::Full(_) => "the agent is not reading its input",
                    mpsc::error::TrySendError::Closed(_) => "the agent's input closed",
                })?;
            }
            Output::Client(message) => {
                send(socket, Message::Text(message.to_string().into())).await;
            }
        }
    }
    Ok(())
}

async fn send(socket: &mut Option<Socket>, message: Message) {
    if let Some(connected) = socket.as_mut()
        && !matches!(
            timeout(Duration::from_secs(2), connected.send(message)).await,
            Ok(Ok(()))
        )
    {
        *socket = None;
    }
}

/// What became of each prompt a client sent, by its client message ID, so
/// that a retry after a reconnect never reaches the agent twice. One prompt
/// is pending at a time.
#[derive(Default)]
pub(crate) struct PromptReceipts {
    order: u64,
    receipts: BTreeMap<String, Receipt>,
}

struct Receipt {
    digest: String,
    order: u64,
    answer: Option<Value>,
}

/// What a prompt with a client message ID may do now.
#[derive(Debug, PartialEq)]
pub(crate) enum Admission {
    /// Never sent: it goes to the agent.
    New,
    Pending,
    Answered(Value),
    /// The same client message ID with other content.
    Conflict,
    /// Another prompt is pending.
    Busy,
}

impl PromptReceipts {
    pub(crate) fn admission(&self, key: &str, digest: &str) -> Admission {
        match self.receipts.get(key) {
            Some(receipt) if receipt.digest != digest => Admission::Conflict,
            Some(Receipt {
                answer: Some(answer),
                ..
            }) => Admission::Answered(answer.clone()),
            Some(_) => Admission::Pending,
            None if self.pending() => Admission::Busy,
            None => Admission::New,
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.receipts
            .values()
            .any(|receipt| receipt.answer.is_none())
    }

    /// The receipt of a prompt sent now.
    pub(crate) fn insert(&mut self, key: String, digest: String) {
        if self.receipts.len() >= MAX_PROMPTS
            && let Some(oldest) = self
                .receipts
                .iter()
                .filter(|(_, receipt)| receipt.answer.is_some())
                .min_by_key(|(_, receipt)| receipt.order)
                .map(|(key, _)| key.clone())
        {
            self.receipts.remove(&oldest);
        }
        self.order += 1;
        self.receipts.insert(
            key,
            Receipt {
                digest,
                order: self.order,
                answer: None,
            },
        );
    }

    pub(crate) fn answer(&mut self, key: &str, answer: Value) {
        if let Some(receipt) = self.receipts.get_mut(key) {
            receipt.answer = Some(answer);
        }
    }

    /// `None` for a prompt never sent, `Some(None)` while it is pending.
    pub(crate) fn get(&self, key: &str) -> Option<Option<&Value>> {
        self.receipts
            .get(key)
            .map(|receipt| receipt.answer.as_ref())
    }
}

/// A prompt's content, without its client message ID, as its receipt knows it.
pub(crate) fn prompt_digest(params: &Map<String, Value>) -> String {
    let bytes = serde_json::to_vec(params).expect("a JSON object serializes");
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_full_book_of_receipts_gives_up_its_oldest_answered_one() {
        let mut receipts = PromptReceipts::default();
        for index in 0..MAX_PROMPTS {
            let key = format!("m{index}");
            receipts.insert(key.clone(), "digest".into());
            receipts.answer(&key, json!({"result": index}));
        }
        receipts.insert("next".into(), "digest".into());
        assert_eq!(receipts.get("m0"), None);
        assert_eq!(receipts.get("m1"), Some(Some(&json!({"result": 1}))));
        assert_eq!(receipts.get("next"), Some(None));
        assert_eq!(receipts.admission("other", "digest"), Admission::Busy);
        assert_eq!(receipts.admission("next", "else"), Admission::Conflict);
        assert_eq!(receipts.admission("next", "digest"), Admission::Pending);
        receipts.answer("next", json!({"result": "done"}));
        assert_eq!(
            receipts.admission("next", "digest"),
            Admission::Answered(json!({"result": "done"}))
        );
        assert_eq!(receipts.admission("other", "digest"), Admission::New);
    }
}
