//! A closed set of read operations. No upstream tool definitions, links,
//! attachments or approval requests are forwarded. Text is untrusted data.

use super::{response, Error, Saved, Service};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize)]
pub(in crate::mail) struct Thread {
    pub id: String,
    pub subject: String,
}

pub(in crate::mail) fn get_thread(saved: &[u8], thread_id: &str) -> Result<String, Error> {
    Service::open()?.get_thread(saved, thread_id)
}

pub(in crate::mail) fn search_threads(saved: &[u8], query: &str) -> Result<Vec<Thread>, Error> {
    Service::open()?.search_threads(saved, query)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

#[derive(Deserialize)]
struct MailThread {
    id: String,
    messages: Vec<Message>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    #[serde(default)]
    subject: String,
    #[serde(default)]
    plaintext_body: String,
}

impl Service<'_> {
    pub(super) fn get_thread(&self, saved: &[u8], thread_id: &str) -> Result<String, Error> {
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
        let text = thread
            .messages
            .into_iter()
            .map(|message| message.plaintext_body)
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.trim().is_empty() || text.len() > 256 * 1024 {
            return Err(Error::Unavailable);
        }
        Ok(text)
    }

    pub(super) fn search_threads(&self, saved: &[u8], query: &str) -> Result<Vec<Thread>, Error> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            threads: Vec<MailThread>,
        }
        if query.len() > 1024 || query.contains(char::is_control) {
            return Err(Error::Unavailable);
        }
        let page: Page = self.read(
            saved,
            json!({
                "name":"search_threads",
                "arguments":{"query":query,"pageSize":20,"view":"THREAD_VIEW_SUMMARY"}
            }),
        )?;
        if page.threads.len() > 20 {
            return Err(Error::Unavailable);
        }
        page.threads
            .into_iter()
            .map(|thread| {
                let subject = thread
                    .messages
                    .into_iter()
                    .next()
                    .ok_or(Error::Unavailable)?
                    .subject;
                if !valid_id(&thread.id) || subject.len() > 4096 {
                    return Err(Error::Unavailable);
                }
                Ok(Thread {
                    id: thread.id,
                    subject,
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
        let mut rpc: Value = response(
            self.http
                .post(self.mail)
                .bearer_auth(&tokens.access_token.0)
                .header("Accept", "application/json, text/event-stream")
                .json(&json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":params})),
            2 * 1024 * 1024,
        )?;
        if rpc["jsonrpc"] != "2.0" || rpc["id"] != 1 || rpc.get("error").is_some() {
            return Err(Error::Unavailable);
        }
        let result = rpc.get_mut("result").ok_or(Error::Unavailable)?;
        if result
            .get("isError")
            .is_some_and(|v| v.as_bool() != Some(false))
            || result["resultType"] == "input_required"
            || result.get("inputRequests").is_some()
        {
            return Err(Error::Unavailable);
        }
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
}
