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
/// A shorter text that comes during a load counts as new, not as a repeated
/// part of the message.
const SHORTEST_PART: usize = 16;

/// The driver's own methods. ACP leaves names that start with `_` to
/// extensions, so none can collide with one of the protocol's.
pub(crate) const PROMPT_STATUS_METHOD: &str = "_dure/prompt_status";
pub(crate) const OPEN_REQUESTS_METHOD: &str = "_dure/open_requests";
/// Adds a prompt to the running turn. The answer says whether the agent took
/// it; the turn's end is still the answer to the turn's own `session/prompt`.
pub(crate) const STEER_METHOD: &str = "_dure/steer";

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
    /// A prompt for the running turn that the agent hasn't taken yet.
    Steer,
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

/// A message the agent is writing, as it has told it so far.
struct Writing {
    /// Its ID, and whether it is a reply rather than a thought. OpenCode's IDs
    /// grow with time, and it thinks before it replies, so these sort.
    name: (String, bool),
    /// Its first chunk.
    chunk: Value,
    text: String,
    /// How much of `text` the replay under way has repeated.
    replayed: usize,
    /// Whether `text` is all of it. What follows a tool call inside a
    /// message, or [`MAX_WRITING`], isn't kept.
    whole: bool,
}

impl Writing {
    fn new(name: (String, bool), chunk: Value, text: &str) -> Self {
        Self {
            name,
            chunk,
            text: text.to_owned(),
            replayed: 0,
            whole: true,
        }
    }

    fn push(&mut self, text: &str) {
        self.whole &= self.text.len() + text.len() <= MAX_WRITING;
        if self.whole {
            self.text.push_str(text);
        }
    }

    /// Takes `text`, which came while a load was under way. The replay tells
    /// each part of a message that is finished in one chunk, and new text
    /// comes in small ones.
    fn read(&mut self, text: &str) {
        let rest = &self.text[self.replayed..];
        if text.len() >= SHORTEST_PART && rest.starts_with(text) {
            self.replayed += text.len();
        } else if !rest.is_empty() && text.len() > rest.len() && text.starts_with(rest) {
            // The part was finished since.
            self.text.truncate(self.replayed);
            self.push(text);
            self.replayed = self.text.len();
        } else {
            self.push(text);
        }
    }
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
    /// Whether the running turn was told to stop.
    stopping: bool,
    /// The agent's requests the client has not answered, oldest first.
    open: Vec<OpenRequest>,
    /// The agent's answer to the one `initialize` it took.
    initialized: Option<Value>,
    /// OpenCode's replay leaves out the message it is writing (measured on
    /// 1.19.6), so what it wrote while no client was connected is added here.
    /// While a load is under way, the messages after it follow it here.
    writing: Vec<Writing>,
    /// The route of the newest `session/load` the agent has not answered.
    loading: Option<String>,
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
                self.stopping = self.prompts.pending();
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
            STEER_METHOD => self.steer(id, params),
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
            self.loading = Some(format!("dure-{}", self.serial));
            self.writing.iter_mut().for_each(|text| text.replayed = 0);
        }
        outputs
    }

    /// Whether the agent's replay leaves out the message it is writing.
    fn replays_only_finished_text(&self) -> bool {
        let answer = self.initialized.as_ref();
        answer.is_some_and(|answer| answer["result"]["agentInfo"]["name"] == "OpenCode")
    }

    /// Passes on what the agent tells, and keeps the message it is writing.
    /// During a load that message and what follows it wait for the end of the
    /// replay, which could otherwise hide them or tell them twice.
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
                && let Some(writing) = self.writing.last_mut()
            {
                writing.whole = false;
            }
            return Some(Output::Client(message));
        };
        let name = (id.to_owned(), kind == "agent_message_chunk");
        let known = self.writing.iter().position(|text| text.name == name);
        if self.loading.is_some() {
            match known {
                Some(at) if self.writing[at].whole => {
                    self.writing[at].read(text);
                    return None;
                }
                None if self.writing.first().is_some_and(|text| text.name < name) => {
                    let writing = Writing::new(name, message.clone(), text);
                    self.writing.push(writing);
                    return None;
                }
                _ => {}
            }
        } else if let Some(at) = known {
            self.writing[at].push(text);
        } else if self.prompts.pending() && self.replays_only_finished_text() {
            self.writing = vec![Writing::new(name, message.clone(), text)];
        }
        Some(Output::Client(message))
    }

    /// The end of a replay: the messages it left out.
    fn written(&mut self) -> Vec<Output> {
        let whole = self.writing.iter().filter(|text| text.whole);
        let outputs = whole.map(|writing| {
            let mut chunk = writing.chunk.clone();
            chunk["params"]["update"]["content"]["text"] = json!(writing.text);
            Output::Client(chunk)
        });
        let outputs = outputs.collect();
        // The agent writes only the newest one still, if its turn runs.
        let ended = self.writing.len().saturating_sub(1);
        self.writing.drain(..ended);
        if !self.prompts.pending() {
            self.writing.clear();
        }
        outputs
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
        if matches!(route.kind, RouteKind::Prompt(_))
            && let Some(steer) = self.steering()
        {
            // The agent (agy 1.6.4) answers a prompt as soon as it takes one
            // more, and goes on with both. The turn ends with the later one.
            let taken = std::mem::replace(steer, route);
            return if taken.connection == self.connection {
                vec![Output::Client(reply(taken.id, json!({})))]
            } else {
                Vec::new()
            };
        }
        match &route.kind {
            // A steer answered before the turn's prompt was refused.
            RouteKind::Forward | RouteKind::Steer => {}
            // A failed initialize is not kept: the next one reaches the agent.
            RouteKind::Initialize if answer.get("result").is_some() => {
                self.initialized = Some(answer.clone());
            }
            RouteKind::Initialize => {}
            // The turn has ended, and with it what the agent asked during it.
            RouteKind::Prompt(key) => {
                self.prompts.answer(key, answer.clone());
                self.stopping = false;
                self.open.clear();
                if self.loading.is_none() {
                    self.writing.clear();
                }
            }
            RouteKind::Load => {
                if self.loading.take_if(|load| load == id).is_some() {
                    outputs = self.written();
                } else {
                    // An earlier connection's load. The newer one's replay follows.
                    self.writing.iter_mut().for_each(|text| text.replayed = 0);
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

    fn steering(&mut self) -> Option<&mut Route> {
        self.routes
            .values_mut()
            .find(|route| route.kind == RouteKind::Steer)
    }

    /// Sends the agent one more prompt for the turn that the prompt
    /// `joinsClientMessageId` began. After that turn's end, or a stop, it
    /// would start a turn nobody asked for.
    fn steer(&mut self, id: Value, mut params: Value) -> Vec<Output> {
        let fields = params.as_object_mut();
        let joined = fields.and_then(|fields| fields.remove("joinsClientMessageId"));
        let runs = joined
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|key| self.prompts.get(key) == Some(None));
        if !runs || self.stopping {
            return vec![refusal(id, "no ACP turn takes another prompt now")];
        }
        if self.steering().is_some() {
            return vec![refusal(id, "another ACP prompt is joining the turn")];
        }
        self.forward(id, "session/prompt", params, RouteKind::Steer)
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
