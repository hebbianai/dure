//! A request opens its own MCP session. The server receives no local
//! capabilities. No server instructions or tool catalog reach the agent.
use super::super::reads::{rpc_result, tool_data};
use super::{Error, Saved, Tracker};
use dure_app::app_sign_in::relay::{
    issues_fit, valid_issue_id, valid_search, ActionV1 as Action, IssueV1 as Issue, MAX_THREADS,
};
use serde::Deserialize;
use serde_json::{json, Value};

const PROTOCOL: &str = "2025-11-25";
const SESSION: &str = "Mcp-Session-Id";

pub(in crate::mail) fn read_issues(bytes: &[u8], action: &Action) -> Result<Vec<Issue>, Error> {
    let api = Tracker::open()?;
    api.read(&api.load(bytes)?, action)
}

#[derive(Deserialize)]
struct Page {
    issues: Vec<Value>,
}

impl Tracker {
    // This service doesn't assert a user identity with a read-only token.
    // Discover the workspace from a canonical issue URL, without loading
    // the issue body. No project grant survives another browser sign-in.
    pub(super) fn workspace(&self, token: &str) -> Result<String, Error> {
        let page: Page = self.call(
            token,
            "list_issues",
            json!({"limit":1,"fields":["id","url"]}),
        )?;
        let [row] = page.issues.as_slice() else {
            return Err(Error::SignIn);
        };
        Ok(identity(row)?.0.to_owned())
    }

    pub(super) fn read(&self, saved: &Saved, action: &Action) -> Result<Vec<Issue>, Error> {
        let token = &saved.access_token.0;
        let fields = ["id", "title", "createdBy", "createdAt", "url"];
        let issues = match action {
            Action::SearchIssues(query) if valid_search(query) => {
                let page: Page = self.call(
                    token,
                    "list_issues",
                    json!({
                        "query":query, "limit":MAX_THREADS, "fields":fields,
                    }),
                )?;
                if page.issues.len() > MAX_THREADS {
                    return Err(Error::TooLong);
                }
                page.issues
                    .iter()
                    .map(|row| issue(row, &saved.workspace, None))
                    .collect::<Result<Vec<_>, _>>()?
            }
            Action::GetIssue(id) if valid_issue_id(id) => {
                let mut fields = fields.to_vec();
                fields.push("description");
                let row: Value = self.call(token, "get_issue", json!({"id":id,"fields":fields}))?;
                vec![issue(&row, &saved.workspace, Some(id))?]
            }
            _ => return Err(Error::Unavailable),
        };
        if !issues_fit(&issues) {
            return Err(Error::TooLong);
        }
        Ok(issues)
    }

    fn call<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        name: &str,
        arguments: Value,
    ) -> Result<T, Error> {
        let request = || {
            self.http
                .post(self.resource())
                .bearer_auth(token)
                .header("Accept", "application/json, text/event-stream")
        };
        let init = request()
            .json(&json!({
                "jsonrpc":"2.0","id":1,"method":"initialize","params":{
                    "protocolVersion":PROTOCOL, "capabilities":{},
                    "clientInfo":{"name":"Dure","version":env!("CARGO_PKG_VERSION")},
                }
            }))
            .send()
            .map_err(|_| Error::Unavailable)?;
        let mut session = init.headers().get(SESSION).cloned();
        if let Some(id) = &mut session {
            if id.is_empty() || id.len() > 1024 || !id.as_bytes().iter().all(u8::is_ascii_graphic) {
                return Err(Error::Unavailable);
            }
            id.set_sensitive(true);
        }
        let hello = rpc_result(init, 1)?;
        let version = hello["protocolVersion"]
            .as_str()
            .ok_or(Error::Unavailable)?;
        if !matches!(version, PROTOCOL | "2025-06-18" | "2025-03-26")
            || !hello["capabilities"]["tools"].is_object()
        {
            return Err(Error::Unavailable);
        }
        let post = |body: Value| {
            let mut builder = request().header("MCP-Protocol-Version", version);
            if let Some(id) = &session {
                builder = builder.header(SESSION, id);
            }
            builder.json(&body).send().map_err(|_| Error::Unavailable)
        };
        let ready = post(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        if ready.status() != 202 {
            return Err(if ready.status() == 401 {
                Error::Reconnect
            } else {
                Error::Unavailable
            });
        }
        let reply = post(json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))?;
        tool_data(rpc_result(reply, 2)?)
    }
}

fn identity(row: &Value) -> Result<(&str, &str), Error> {
    let url = row["url"]
        .as_str()
        .and_then(|s| s.strip_prefix("https://linear.app/"))
        .ok_or(Error::Unavailable)?;
    let (workspace, tail) = url.split_once("/issue/").ok_or(Error::Unavailable)?;
    let id = tail.split('/').next().ok_or(Error::Unavailable)?;
    // Some responses include a separate identifier and use id for the UUID.
    let key = row.get("identifier").unwrap_or(&row["id"]).as_str();
    if !valid_issue_id(workspace)
        || !valid_issue_id(id)
        || key.is_none_or(|key| !key.eq_ignore_ascii_case(id))
    {
        return Err(Error::Unavailable);
    }
    Ok((workspace, id))
}

fn issue(row: &Value, expected_workspace: &str, requested: Option<&str>) -> Result<Issue, Error> {
    let (workspace, id) = identity(row)?;
    if workspace != expected_workspace {
        return Err(Error::WrongAccount);
    }
    if requested.is_some_and(|wanted| !wanted.eq_ignore_ascii_case(id)) {
        return Err(Error::Unavailable);
    }
    let date = row["createdAt"].as_str().ok_or(Error::Unavailable)?;
    chrono::DateTime::parse_from_rfc3339(date).map_err(|_| Error::Unavailable)?;
    let text = match (requested, row.get("description")) {
        (None, _) | (Some(_), Some(Value::Null)) => String::new(),
        (Some(_), Some(Value::String(text))) => plain(text),
        _ => return Err(Error::Unavailable),
    };
    let header = |key: &str| {
        row[key]
            .as_str()
            .filter(|s| !s.trim().is_empty() && !s.contains(char::is_control))
            .map(plain)
            .ok_or(Error::Unavailable)
    };
    Ok(Issue {
        id: id.to_owned(),
        title: header("title")?,
        author: match row.get("createdBy") {
            None | Some(Value::Null) => "No author provided".to_owned(),
            Some(_) => header("createdBy")?,
        },
        date: date.to_owned(),
        text,
    })
}

// Upload links can carry access in their query string. Remove the entire
// word, including any surrounding markup, in every user-authored field.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        let lower = word.to_ascii_lowercase();
        if lower.contains("//") || lower.contains("uploads.linear.app") || lower.contains("%2f%2f")
        {
            out.push('…');
            out.push_str(&part[word.len()..]);
        } else {
            out.push_str(part);
        }
    }
    out
}
