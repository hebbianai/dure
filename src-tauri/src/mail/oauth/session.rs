//! One Streamable HTTP session per read. Custom endpoints prepare a newly
//! resolved, pinned request at each step, including the notification.
use super::{
    reads::{rpc_reply, rpc_result, RpcReply},
    Error, Instant, RequestBuilder, Response,
};
use reqwest::header::HeaderValue;
use serde_json::{json, Value};

const PROTOCOL: &str = "2025-11-25";
const SESSION: &str = "Mcp-Session-Id";

pub(super) struct Session<F> {
    request: F,
    deadline: Option<Instant>,
    session: Option<HeaderValue>,
    version: String,
    id: u64,
    pub info: Value,
}

pub(super) fn initialize(request: RequestBuilder) -> RequestBuilder {
    request
        .header("Accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":PROTOCOL, "capabilities":{},
                "clientInfo":{"name":"Dure","version":env!("CARGO_PKG_VERSION")},
            }
        }))
}

fn send(request: RequestBuilder, deadline: Option<Instant>) -> Result<Response, Error> {
    let reply = request.send().map_err(|_| {
        if deadline.is_some_and(|end| Instant::now() >= end) {
            Error::Timeout
        } else {
            Error::Unavailable
        }
    })?;
    if reply.status() == 401 {
        return Err(Error::Reconnect);
    }
    if reply.status() == 403 {
        return Err(Error::Forbidden);
    }
    if !reply.status().is_success() && reply.status() != 400 {
        return Err(Error::Unavailable);
    }
    Ok(reply)
}

impl<F: Fn() -> Result<RequestBuilder, Error>> Session<F> {
    pub fn open(deadline: Option<Instant>, request: F) -> Result<Self, Error> {
        let init = send(initialize(request()?), deadline)?;
        let mut session = init.headers().get(SESSION).cloned();
        if let Some(id) = &mut session {
            if id.is_empty() || id.len() > 1024 || !id.as_bytes().iter().all(u8::is_ascii_graphic) {
                return Err(Error::Unavailable);
            }
            id.set_sensitive(true);
        }
        let mut hello = rpc_result(init, 1, deadline)?;
        let version = hello["protocolVersion"]
            .as_str()
            .ok_or(Error::Unavailable)?;
        if !matches!(version, PROTOCOL | "2025-06-18" | "2025-03-26")
            || !hello["capabilities"]["tools"].is_object()
        {
            return Err(Error::Unavailable);
        }
        let client = Self {
            request,
            deadline,
            session,
            version: version.to_owned(),
            id: 1,
            info: hello["serverInfo"].take(),
        };
        let ready = send(
            client.prepare(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?,
            deadline,
        )?;
        if ready.status() != 202 {
            return Err(Error::Unavailable);
        }
        Ok(client)
    }

    fn prepare(&self, body: Value) -> Result<RequestBuilder, Error> {
        let mut builder = (self.request)()?
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", &self.version);
        if let Some(id) = &self.session {
            builder = builder.header(SESSION, id);
        }
        Ok(builder.json(&body))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        self.checked_request(method, params, || Ok(()))?.success()
    }

    pub fn checked_request(
        &mut self,
        method: &str,
        params: Value,
        current: impl FnOnce() -> Result<(), Error>,
    ) -> Result<RpcReply, Error> {
        self.id += 1;
        let builder =
            self.prepare(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))?;
        current()?;
        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(Error::Unavailable);
        }
        rpc_reply(send(builder, self.deadline)?, self.id, self.deadline)
    }
}
