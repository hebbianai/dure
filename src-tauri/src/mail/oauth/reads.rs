//! A closed set of read operations. No upstream tool definitions, links,
//! attachments or approval requests are forwarded. Text is untrusted data.

use super::{bounded_with_deadline, json_response_until, Error, Instant, Saved, Service};
use serde::Deserialize;
use serde_json::{json, Value};

use dure_app::app_sign_in::relay::{messages_fit, MAX_HEADER_BYTES, MAX_THREADS};
use dure_app::app_sign_in::relay::{MessageV1 as Message, ThreadV1 as Thread};

pub(in crate::mail) fn get_thread(
    saved: &[u8],
    thread_id: &str,
    deadline: Instant,
) -> Result<Vec<Message>, Error> {
    Service::open_until(deadline)?.get_thread(saved, thread_id)
}

pub(in crate::mail) fn search_threads(
    saved: &[u8],
    query: &str,
    deadline: Instant,
) -> Result<Vec<Thread>, Error> {
    Service::open_until(deadline)?.search_threads(saved, query)
}

const MAX_RPC_BYTES: u64 = 2 * 1024 * 1024;

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    threads: Vec<MailThread>,
}

#[derive(Deserialize)]
struct MailThread {
    id: String,
    #[serde(default)]
    messages: Vec<MailMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MailMessage {
    #[serde(default)]
    sender: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    plaintext_body: String,
}

impl Service<'_> {
    // Check the service is enabled before saving a grant, without fetching any mail content.
    pub(super) fn check_mail(&self, access_token: &str) -> Result<(), Error> {
        let page: Page = self.call(
            access_token,
            json!({
                "name":"search_threads",
                "arguments":{"query":"in:inbox","pageSize":1,"view":"THREAD_VIEW_IDS_ONLY"}
            }),
        )?;
        if page.threads.len() > 1 || page.threads.iter().any(|thread| !valid_id(&thread.id)) {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    pub(super) fn get_thread(&self, saved: &[u8], thread_id: &str) -> Result<Vec<Message>, Error> {
        if !valid_id(thread_id) {
            return Err(Error::Unavailable);
        }
        let thread: MailThread = self.read(
            saved,
            json!({
                "name":"get_thread",
                "arguments":{"threadId":thread_id,"messageFormat":"PLAIN_TEXT"}
            }),
        )?;
        if thread.id != thread_id || thread.messages.is_empty() {
            return Err(Error::Unavailable);
        }
        let messages: Vec<_> = thread
            .messages
            .into_iter()
            .map(|message| Message {
                sender: message.sender,
                date: message.date,
                text: message.plaintext_body,
            })
            .collect();
        if !messages_fit(&messages) {
            return Err(Error::TooLong);
        }
        if messages
            .iter()
            .all(|message| message.text.trim().is_empty())
        {
            return Err(Error::Unavailable);
        }
        Ok(messages)
    }

    pub(super) fn search_threads(&self, saved: &[u8], query: &str) -> Result<Vec<Thread>, Error> {
        if query.len() > 1024 || query.contains(char::is_control) {
            return Err(Error::Unavailable);
        }
        let page: Page = self.read(
            saved,
            json!({
                "name":"search_threads",
                "arguments":{"query":query,"pageSize":MAX_THREADS,"view":"THREAD_VIEW_SUMMARY"}
            }),
        )?;
        if page.threads.len() > MAX_THREADS {
            return Err(Error::Unavailable);
        }
        page.threads
            .into_iter()
            .map(|thread| {
                let MailMessage {
                    subject,
                    sender,
                    date,
                    ..
                } = thread
                    .messages
                    .into_iter()
                    .next()
                    .ok_or(Error::Unavailable)?;
                if !valid_id(&thread.id)
                    || [&subject, &sender, &date]
                        .iter()
                        .any(|header| header.len() > MAX_HEADER_BYTES)
                {
                    return Err(Error::Unavailable);
                }
                Ok(Thread {
                    id: thread.id,
                    subject,
                    sender,
                    date,
                })
            })
            .collect()
    }

    fn read<T: serde::de::DeserializeOwned>(
        &self,
        bytes: &[u8],
        params: Value,
    ) -> Result<T, Error> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|_| Error::Reconnect)?;
        let (tokens, _) = self.exchange(
            &saved.client,
            Some(&saved.account),
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &saved.refresh_token.0),
            ],
        )?;
        self.call(&tokens.access_token.0, params)
    }

    fn call<T: serde::de::DeserializeOwned>(
        &self,
        access_token: &str,
        params: Value,
    ) -> Result<T, Error> {
        let reply = self
            .bounded_request(
                self.http
                    .post(self.mail)
                    .bearer_auth(access_token)
                    .header("Accept", "application/json, text/event-stream")
                    .json(
                        &json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":params}),
                    ),
            )?
            .send()
            .map_err(|_| Error::Unavailable)?;
        if !reply.status().is_success() {
            return json_response_until(reply, MAX_RPC_BYTES, self.deadline);
        }
        let result = rpc_result(reply, 1, self.deadline).map_err(|error| match error {
            Error::TooLong if params["name"] != "get_thread" => Error::Unavailable,
            _ => error,
        })?;
        tool_data(result)
    }
}

pub(super) fn tool_data<T: serde::de::DeserializeOwned>(mut result: Value) -> Result<T, Error> {
    if let Some(data) = result.get_mut("structuredContent") {
        return serde_json::from_value(data.take()).map_err(|_| Error::Unavailable);
    }
    // Older MCP responses encode the same JSON as a single text item.
    let content = result["content"].as_array().ok_or(Error::Unavailable)?;
    if content.len() != 1 || content[0]["type"] != "text" {
        return Err(Error::Unavailable);
    }
    let text = content[0]["text"].as_str().ok_or(Error::Unavailable)?;
    serde_json::from_str(text).map_err(|_| Error::Unavailable)
}

pub(super) enum RpcReply {
    Success(Value),
    InvalidRequest(String),
    ToolError(Value),
}

impl RpcReply {
    pub fn success(self) -> Result<Value, Error> {
        match self {
            Self::Success(result) => Ok(result),
            _ => Err(Error::Unavailable),
        }
    }
}

pub(super) fn rpc_result(
    reply: reqwest::blocking::Response,
    id: u64,
    deadline: Option<Instant>,
) -> Result<Value, Error> {
    rpc_reply(reply, id, deadline)?.success()
}

pub(super) fn rpc_reply(
    reply: reqwest::blocking::Response,
    id: u64,
    deadline: Option<Instant>,
) -> Result<RpcReply, Error> {
    let bad_request = reply.status() == 400;
    let mut rpc = mcp_response(reply, deadline)?;
    if rpc["jsonrpc"] != "2.0" || rpc["id"] != id || rpc.get("method").is_some() {
        return Err(Error::Unavailable);
    }
    if let Some(error) = rpc.get("error") {
        // Only request, method and parameter errors say that this call was
        // rejected. An internal error can follow a completed action.
        if rpc.get("result").is_none() && matches!(error["code"].as_i64(), Some(-32602..=-32600)) {
            let message = error["message"].as_str().ok_or(Error::Unavailable)?;
            return Ok(RpcReply::InvalidRequest(message.to_owned()));
        }
        return Err(Error::Unavailable);
    }
    let result = rpc.get_mut("result").ok_or(Error::Unavailable)?;
    if bad_request
        || result["resultType"] == "input_required"
        || result.get("inputRequests").is_some()
    {
        return Err(Error::Unavailable);
    }
    match result.get("isError") {
        None | Some(Value::Bool(false)) => Ok(RpcReply::Success(result.take())),
        Some(Value::Bool(true)) => Ok(RpcReply::ToolError(result.take())),
        _ => Err(Error::Unavailable),
    }
}

fn mcp_response(
    reply: reqwest::blocking::Response,
    deadline: Option<Instant>,
) -> Result<Value, Error> {
    let streamed = reply
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"));
    if streamed {
        first_message_until(reply, MAX_RPC_BYTES, deadline)
    } else {
        serde_json::from_slice(&bounded_with_deadline(reply, MAX_RPC_BYTES, deadline)?)
            .map_err(|_| Error::Unavailable)
    }
}

struct DeadlineRead<R> {
    inner: R,
    deadline: Option<Instant>,
}

impl<R: std::io::Read> std::io::Read for DeadlineRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.deadline.is_some_and(|limit| Instant::now() >= limit) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "deadline exceeded",
            ));
        }
        let count = self.inner.read(buf)?;
        if count > 0 && self.deadline.is_some_and(|limit| Instant::now() >= limit) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "deadline exceeded",
            ));
        }
        Ok(count)
    }
}

// An MCP stream can stay open after the reply. Bound all bytes, including
// keepalives, and require the blank line that ends the first data event.
#[cfg(test)]
fn first_message(body: impl std::io::Read, limit: u64) -> Result<Value, Error> {
    first_message_until(body, limit, None)
}

fn first_message_until(
    body: impl std::io::Read,
    limit: u64,
    deadline: Option<Instant>,
) -> Result<Value, Error> {
    use std::io::{BufRead, BufReader, Read};
    use zeroize::Zeroizing;

    let mut reader = BufReader::new(
        DeadlineRead {
            inner: body,
            deadline,
        }
        .take(limit),
    );
    let mut data = Zeroizing::new(String::new());
    let mut line = Zeroizing::new(String::new());
    loop {
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(Error::Timeout);
        }
        line.clear();
        reader.read_line(&mut line).map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut
                || deadline.is_some_and(|end| Instant::now() >= end)
            {
                Error::Timeout
            } else {
                Error::Unavailable
            }
        })?;
        if !line.ends_with('\n') && reader.get_ref().limit() == 0 {
            return Err(Error::TooLong);
        }
        let field = line.strip_suffix('\n').ok_or(Error::Unavailable)?;
        let field = field.strip_suffix('\r').unwrap_or(field);
        if field.is_empty() {
            if !data.trim().is_empty() {
                return serde_json::from_str(&data).map_err(|_| Error::Unavailable);
            }
            data.clear();
        } else if let Some(event) = field.strip_prefix("event:") {
            if !matches!(event.trim(), "" | "message") {
                return Err(Error::Unavailable);
            }
        } else if let Some(text) = field.strip_prefix("data:") {
            data.push_str(text.strip_prefix(' ').unwrap_or(text));
            data.push('\n');
        }
    }
}

#[test]
fn a_trickling_body_or_stream_stops_at_the_deadline() {
    use std::time::Duration;

    struct Trickle {
        chunk: &'static [u8],
        delay: Duration,
    }
    impl std::io::Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.delay);
            let n = buf.len().min(self.chunk.len());
            buf[..n].copy_from_slice(&self.chunk[..n]);
            Ok(n)
        }
    }

    let start = Instant::now();
    let deadline = start + Duration::from_millis(80);
    let body_result = super::bounded_until(
        Trickle {
            chunk: b"a",
            delay: Duration::from_millis(20),
        },
        8192,
        deadline,
    );
    assert_eq!(body_result.err(), Some(Error::Timeout));
    assert!(start.elapsed() < Duration::from_secs(1));

    for chunk in [b": ping\n".as_slice(), b"a".as_slice()] {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(80);
        let stream_result = first_message_until(
            Trickle {
                chunk,
                delay: Duration::from_millis(20),
            },
            8192,
            Some(deadline),
        );
        assert_eq!(stream_result.err(), Some(Error::Timeout));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn the_stream_limit_includes_comments_and_the_terminator() {
    use std::io::Read as _;

    let event = b": ping\n\ndata: {}\n\n";
    let limit = event.len() as u64;
    assert_eq!(
        first_message(event.as_slice().chain(std::io::repeat(0)), limit + 100),
        Ok(json!({}))
    );
    assert_eq!(
        first_message(event.as_slice(), limit - 1),
        Err(Error::TooLong)
    );
    for invalid in [b"data: {}".as_slice(), b"event: error\ndata: {}\n\n"] {
        assert_eq!(first_message(invalid, 64), Err(Error::Unavailable));
    }
}
