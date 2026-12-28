//! What the driver remembers between the control plane and the agent: the
//! routes of the requests in flight, a receipt for each prompt, the agent's
//! own open requests, the message it is writing, and its `initialize` answer.
//! The agent keeps the conversation, so nothing here is written down.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::stdio_connection_driver::{
    Admission, Error, MAX_BYTES, Output, PromptReceipts, Relay, prompt_digest,
};

/// The most requests in flight each way, and the most bytes the agent's open
/// requests may hold.
const MAX_ROUTES: usize = 256;
const MAX_OPEN_REQUESTS: usize = 256;
const MAX_OPEN_BYTES: usize = MAX_BYTES;
/// The longest message kept while the agent writes it.
const MAX_WRITING: usize = 4 * 1024 * 1024;

/// The driver's own methods. ACP leaves names that start with `_` to
/// extensions, so none can collide with one of the protocol's.
pub(crate) const PROMPT_STATUS_METHOD: &str = "_dure/prompt_status";
pub(crate) const OPEN_REQUESTS_METHOD: &str = "_dure/open_requests";

/// The client methods a managed Chat runtime sends on. Signing in and out
/// stay with Dure's own account flows, so `authenticate` is not among them.
const FORWARDED_REQUESTS: &[&str] = &[
    "session/new",
    "session/resume",
    "session/set_mode",
    "session/set_model",
    "session/set_config_option",
];

#[derive(PartialEq)]
enum RouteKind {
    Forward,
    Initialize,
    Load,
    Prompt(String),
}

struct Route {
    connection: u64,
    id: Value,
    kind: RouteKind,
}

struct OpenRequest {
    key: String,
    request: Value,
    bytes: usize,
}

/// The message the agent is writing, as it has told it so far.
struct Writing {
    /// Its session, kind and ID.
    name: [String; 3],
    /// Its first chunk.
    chunk: Value,
    text: String,
    /// Whether the agent still writes it. A tool call or plan ends a text,
    /// and the agent's replay then holds it.
    open: bool,
}

/// A `session/load` the agent has not answered.
struct Loading {
    route: String,
    /// What came for the message the agent is writing, kept until the answer:
    /// its replay's text, or new text.
    text: String,
}

/// The approvals the launch's permission mode already gave. The driver answers
/// them itself, so a turn goes on while no Dure app is connected.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Allowed {
    /// The person answers each one.
    #[default]
    Nothing,
    Edits,
    Everything,
}

impl Allowed {
    pub(super) fn parse(value: &str) -> Option<Self> {
        match value {
            "edits" => Some(Self::Edits),
            "everything" => Some(Self::Everything),
            _ => None,
        }
    }

    /// The agent's own one-time option for its permission `request`, if this
    /// allows it.
    fn option(self, request: &Value) -> Option<&Value> {
        let allows = match self {
            Self::Nothing => false,
            Self::Edits => request["params"]["toolCall"]["kind"] == "edit",
            Self::Everything => true,
        };
        if !allows || request["method"] != "session/request_permission" {
            return None;
        }
        let options = request["params"]["options"].as_array()?;
        let once = options.iter().find(|option| option["kind"] == "allow_once");
        once?.get("optionId")
    }
}

#[derive(Default)]
pub(super) struct AcpRelay {
    allowed: Allowed,
    serial: u64,
    connection: u64,
    routes: BTreeMap<String, Route>,
    prompts: PromptReceipts,
    /// The agent's requests the client has not answered, oldest first.
    open: Vec<OpenRequest>,
    /// The agent's answer to the one `initialize` it took.
    initialized: Option<Value>,
    /// OpenCode's replay leaves out the message it is writing (measured on
    /// 1.19.6), so what it wrote while no client was connected is added here.
    writing: Option<Writing>,
    loading: Option<Loading>,
}

impl Relay for AcpRelay {
    fn connect(&mut self) {
        self.connection += 1;
    }

    fn on_client(&mut self, message: Value) -> Result<Vec<Output>, Error> {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Ok(self.client_answer(&message).into_iter().collect());
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = message.get("id").cloned() else {
            // The only notification a managed runtime sends.
            return Ok(if method == "session/cancel" {
                vec![Output::Agent(
                    json!({"jsonrpc": "2.0", "method": method, "params": params}),
                )]
            } else {
                Vec::new()
            });
        };
        Ok(match method {
            PROMPT_STATUS_METHOD => vec![self.prompt_status(id, &params)],
            OPEN_REQUESTS_METHOD => vec![Output::Client(reply(
                id,
                json!({"requests": self.open.iter().map(|open| &open.request).collect::<Vec<_>>()}),
            ))],
            "initialize" => self.initialize(id, params),
            "session/prompt" => self.prompt(id, params),
            "session/load" => self.load(id, params),
            method if FORWARDED_REQUESTS.contains(&method) => {
                self.forward(id, method, params, RouteKind::Forward)
            }
            _ => vec![refusal(id, "outside the managed ACP session contract")],
        })
    }

    fn on_agent(&mut self, message: Value) -> Result<Vec<Output>, Error> {
        let id = message.get("id").cloned();
        Ok(match (message.get("method").and_then(Value::as_str), id) {
            (None, Some(id)) => self.agent_answer(&id, &message),
            (Some(_), Some(id)) => self.agent_request(id, message),
            (Some(method), None) => {
                if method == "$/cancel_request"
                    && let Some(cancelled) = message.pointer("/params/requestId")
                {
                    let key = cancelled.to_string();
                    self.open.retain(|open| open.key != key);
                }
                if method == "session/update" {
                    self.agent_update(message).into_iter().collect()
                } else {
                    vec![Output::Client(message)]
                }
            }
            (None, None) => Vec::new(),
        })
    }
}

impl AcpRelay {
    pub(super) fn allowing(allowed: Allowed) -> Self {
        Self {
            allowed,
            ..Self::default()
        }
    }

    /// The client's answer to one of the agent's requests. An answer to a
    /// request that is no longer open is late, and the agent has moved on.
    fn client_answer(&mut self, message: &Value) -> Option<Output> {
        let key = message.get("id")?.to_string();
        message.get("result").or_else(|| message.get("error"))?;
        let index = self.open.iter().position(|open| open.key == key)?;
        let open = self.open.remove(index);
        Some(Output::Agent(answered(
            open.request["id"].clone(),
            &answer(message),
        )))
    }

    /// An agent that asks again, as it may when a conversation is loaded,
    /// still asks once.
    fn agent_request(&mut self, id: Value, request: Value) -> Vec<Output> {
        if let Some(option) = self.allowed.option(&request) {
            let outcome = json!({"outcome": {"outcome": "selected", "optionId": option}});
            return vec![Output::Agent(reply(id, outcome))];
        }
        let key = id.to_string();
        self.open.retain(|open| open.key != key);
        let bytes = request.to_string().len();
        let held = self.open.iter().map(|open| open.bytes).sum::<usize>();
        if self.open.len() >= MAX_OPEN_REQUESTS || held + bytes > MAX_OPEN_BYTES {
            return vec![Output::Agent(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32603, "message": "Dure has too many open requests from this agent"},
            }))];
        }
        self.open.push(OpenRequest {
            key,
            request: request.clone(),
            bytes,
        });
        vec![Output::Client(request)]
    }

    fn load(&mut self, id: Value, params: Value) -> Vec<Output> {
        let outputs = self.forward(id, "session/load", params, RouteKind::Load);
        if matches!(outputs.as_slice(), [Output::Agent(_)]) {
            self.loading = Some(Loading {
                route: format!("dure-{}", self.serial),
                text: self
                    .loading
                    .take()
                    .map_or_else(String::new, |load| load.text),
            });
        }
        outputs
    }

    /// Passes on what the agent tells, and keeps the message it is writing.
    fn agent_update(&mut self, message: Value) -> Option<Output> {
        let update = &message["params"]["update"];
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        let text = update["content"]["text"].as_str();
        let of_message = (update["messageId"].as_str(), text);
        let ("agent_message_chunk" | "agent_thought_chunk", (Some(id), Some(text))) =
            (kind, of_message)
        else {
            if self.loading.is_none()
                && matches!(kind, "tool_call" | "tool_call_update" | "plan")
                && let Some(writing) = &mut self.writing
            {
                writing.open = false;
            }
            return Some(Output::Client(message));
        };
        let session = message["params"]["sessionId"].as_str().unwrap_or_default();
        let name = [session, kind, id].map(str::to_owned);
        match (&mut self.writing, &mut self.loading) {
            (Some(writing), Some(loading)) if writing.open && writing.name == name => {
                loading.text.push_str(text);
                return None;
            }
            (_, Some(_)) => {}
            (Some(writing), None) if writing.name == name => {
                writing.open &= writing.text.len() + text.len() <= MAX_WRITING;
                if writing.open {
                    writing.text.push_str(text);
                }
            }
            (writing, None) if self.prompts.pending() => {
                *writing = Some(Writing {
                    name,
                    text: text.to_owned(),
                    chunk: message.clone(),
                    open: true,
                });
            }
            (_, None) => {}
        }
        Some(Output::Client(message))
    }

    /// The message the agent is writing, whole, for the end of a replay.
    fn written(&mut self) -> Option<Output> {
        let text = std::mem::take(&mut self.loading.as_mut()?.text);
        let writing = self.writing.as_mut().filter(|writing| writing.open)?;
        if text.starts_with(&writing.text) {
            writing.text = text;
        } else {
            writing.text.push_str(&text);
        }
        let mut chunk = writing.chunk.clone();
        chunk["params"]["update"]["content"]["text"] = json!(writing.text);
        Some(Output::Client(chunk))
    }

    fn agent_answer(&mut self, id: &Value, message: &Value) -> Vec<Output> {
        let Some((route, id)) = id
            .as_str()
            .and_then(|id| Some((self.routes.remove(id)?, id)))
        else {
            return Vec::new();
        };
        let answer = answer(message);
        let mut outputs = Vec::new();
        match &route.kind {
            RouteKind::Forward => {}
            // A failed initialize is not kept: the next one reaches the agent.
            RouteKind::Initialize if answer.get("result").is_some() => {
                self.initialized = Some(answer.clone());
            }
            RouteKind::Initialize => {}
            // The turn has ended, and with it what the agent asked during it.
            RouteKind::Prompt(key) => {
                self.prompts.answer(key, answer.clone());
                self.open.clear();
                if self.loading.is_none() {
                    self.writing = None;
                }
            }
            RouteKind::Load => {
                let written = self.written();
                // An earlier connection's load leaves the newer one open.
                if self.loading.take_if(|load| load.route == id).is_some() {
                    outputs.extend(written);
                    if !self.prompts.pending() {
                        self.writing = None;
                    }
                }
            }
        }
        if route.connection != self.connection {
            return Vec::new();
        }
        outputs.push(Output::Client(answered(route.id, &answer)));
        outputs
    }

    /// The agent is initialized once per process. A later connection reads
    /// its answer whatever it declares, so a newer backend reaches an agent
    /// an older one started.
    fn initialize(&mut self, id: Value, params: Value) -> Vec<Output> {
        if let Some(answer) = &self.initialized {
            return vec![Output::Client(answered(id, answer))];
        }
        if let Some(outputs) = self.adopt(
            &id,
            &RouteKind::Initialize,
            "ACP initialize is still pending",
        ) {
            return outputs;
        }
        self.forward(id, "initialize", params, RouteKind::Initialize)
    }

    /// A prompt runs once per client message ID. A retry of an answered one
    /// reads its receipt, and a retry of a running one gets its answer when
    /// the turn ends. One prompt runs at a time; the client holds the next
    /// one until this one ends.
    fn prompt(&mut self, id: Value, mut params: Value) -> Vec<Output> {
        let Some((key, digest)) = params.as_object_mut().and_then(|fields| {
            let key = fields.remove("clientMessageId")?.as_str()?.to_owned();
            Some((key, prompt_digest(fields)))
        }) else {
            return vec![refusal(id, "ACP prompt needs a client message ID")];
        };
        match self.prompts.admission(&key, &digest) {
            Admission::New => {
                let outputs =
                    self.forward(id, "session/prompt", params, RouteKind::Prompt(key.clone()));
                if matches!(outputs.as_slice(), [Output::Agent(_)]) {
                    self.prompts.insert(key, digest);
                }
                outputs
            }
            Admission::Pending => {
                let pending = "ACP prompt acceptance is still pending";
                self.adopt(&id, &RouteKind::Prompt(key), pending)
                    .unwrap_or_else(|| vec![refusal(id, pending)])
            }
            Admission::Answered(answer) => vec![Output::Client(answered(id, &answer))],
            Admission::Conflict => vec![refusal(id, "ACP prompt identity conflict")],
            Admission::Busy => vec![refusal(id, "ACP prompt admission unavailable")],
        }
    }

    /// Hands the answer the agent still owes an earlier connection for
    /// `kind` to the request `id` of this one, as a retry after a reconnect.
    /// A retry on the same connection is refused as `pending`, so its first
    /// request keeps the answer. `None` if the agent owes no such answer.
    fn adopt(&mut self, id: &Value, kind: &RouteKind, pending: &str) -> Option<Vec<Output>> {
        let connection = self.connection;
        let route = self.routes.values_mut().find(|route| route.kind == *kind)?;
        if route.connection == connection {
            return Some(vec![refusal(id.clone(), pending)]);
        }
        route.connection = connection;
        route.id = id.clone();
        Some(Vec::new())
    }

    /// What became of the prompt with a client message ID: never sent,
    /// still running, or answered, with the agent's answer.
    fn prompt_status(&self, id: Value, params: &Value) -> Output {
        let Some(key) = params.get("clientMessageId").and_then(Value::as_str) else {
            return refusal(id, "ACP prompt status needs a client message ID");
        };
        let status = match self.prompts.get(key) {
            None => json!({"status": "missing"}),
            Some(None) => json!({"status": "pending"}),
            Some(Some(answer)) => json!({"status": "answered", "answer": answer}),
        };
        Output::Client(reply(id, status))
    }

    fn forward(&mut self, id: Value, method: &str, params: Value, kind: RouteKind) -> Vec<Output> {
        if self.routes.len() >= MAX_ROUTES {
            return vec![refusal(id, "ACP request capacity exceeded")];
        }
        self.serial += 1;
        let upstream = format!("dure-{}", self.serial);
        self.routes.insert(
            upstream.clone(),
            Route {
                connection: self.connection,
                id,
                kind,
            },
        );
        vec![Output::Agent(json!({
            "jsonrpc": "2.0", "id": upstream, "method": method, "params": params,
        }))]
    }
}

/// The `result` or `error` member of an answer. One with neither failed.
fn answer(message: &Value) -> Value {
    for member in ["result", "error"] {
        if let Some(value) = message.get(member) {
            return Value::Object(Map::from_iter([(member.to_owned(), value.clone())]));
        }
    }
    json!({"error": {"code": -32603, "message": "the agent answered with neither a result nor an error"}})
}

fn answered(id: Value, answer: &Value) -> Value {
    let mut message = answer.clone();
    message["jsonrpc"] = json!("2.0");
    message["id"] = id;
    message
}

fn reply(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn refusal(id: Value, reason: &str) -> Output {
    Output::Client(json!({
        "jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": reason},
    }))
}
