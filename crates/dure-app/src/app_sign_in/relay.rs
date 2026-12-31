//! A connection's grants and one request at a time on its desktop's stream.
//! The desktop never supplies a credential or accepts a service method here.

use super::ConnectionIdV1;
use crate::{AgentIdV1, AgentSpawnParentV1, ProjectIdV1};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const REGISTER: &str = "apps.relay";
pub const CAPABILITY: &str = "apps.relay.v1";
pub const ISSUES_CAPABILITY: &str = "apps.issues.v1";
pub const CUSTOM_CAPABILITY: &str = "apps.custom.v1";
pub const CHECK_WRITE: &str = "apps.check_write";
pub const WITHDRAW_CAPABILITY: &str = "apps.withdraw.v1";
pub const WRITE_CAPABILITY: &str = "apps.write.v1";
pub const MAX_CUSTOM_ACCOUNTS: usize = 16;
pub const MAX_CUSTOM_TOOLS: usize = 64;
pub const MAX_QUERY_BYTES: usize = 8192;
pub const MAX_MAIL_ACCOUNTS: usize = 64;
pub const MAX_ISSUE_ACCOUNTS: usize = 1;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ServiceV1 {
    #[default]
    Mail,
    Issues,
    Custom,
}

impl ServiceV1 {
    pub fn is_mail(&self) -> bool {
        *self == Self::Mail
    }
}

/// The backend's durable home and the registered folder and repository.
/// Profile names, process generations and slugs alone may all be reused.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectV1 {
    pub id: ProjectIdV1,
    pub scope_id: String,
    pub root_id: String,
    pub repository_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantV1 {
    // Original mail-only peers reject unknown fields.
    #[serde(default, skip_serializing_if = "ServiceV1::is_mail")]
    pub service: ServiceV1,
    pub connection_id: ConnectionIdV1,
    pub account: String,
    pub projects: BTreeSet<ProjectV1>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnapshotV1 {
    pub schema_version: u16,
    pub grants: Vec<GrantV1>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueryV1 {
    pub connection_id: ConnectionIdV1,
    pub project: ProjectV1,
    pub action: ActionV1,
}

/// The signed desktop checks liveness while a card waits, then asks the
/// backend to wake just that session. Neither path can authorize a call.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum WriteCheckV1 {
    #[default]
    Current,
    Waiting,
    Answered(String),
    Closed(String),
}

/// Filled by the backend after checking the local peer, session and agent.
/// A pending request belongs to this exact process generation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteCallerV1 {
    pub agent: AgentIdV1,
    pub session: AgentSpawnParentV1,
    pub pid: u32,
    pub start_marker: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ActionV1 {
    Read(String),
    Search(String),
    GetIssue(String),
    SearchIssues(String),
    ListTools,
    CallTool {
        tool: String,
        arguments: serde_json::Value,
    },
    ListWrites,
    RequestWrite {
        caller: WriteCallerV1,
        tool: String,
        arguments: serde_json::Value,
    },
    WithdrawWrite {
        caller: WriteCallerV1,
        ticket: String,
    },
    FinishWrite {
        caller: WriteCallerV1,
        ticket: String,
    },
}

impl ActionV1 {
    pub fn service(&self) -> ServiceV1 {
        match self {
            Self::ListTools
            | Self::CallTool { .. }
            | Self::ListWrites
            | Self::RequestWrite { .. }
            | Self::WithdrawWrite { .. }
            | Self::FinishWrite { .. } => ServiceV1::Custom,
            Self::Read(_) | Self::Search(_) => ServiceV1::Mail,
            Self::GetIssue(_) | Self::SearchIssues(_) => ServiceV1::Issues,
        }
    }
}

pub fn valid_issue_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

pub fn valid_search(query: &str) -> bool {
    !query.trim().is_empty() && query.len() <= 1024 && !query.contains(char::is_control)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadV1 {
    pub id: String,
    pub subject: String,
    pub sender: String,
    pub date: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageV1 {
    pub sender: String,
    pub date: String,
    pub text: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueV1 {
    pub id: String,
    pub title: String,
    pub author: String,
    pub date: String,
    pub text: String,
}

pub const MAX_MESSAGES: usize = 100;
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024;
pub const MAX_HEADER_BYTES: usize = 4096;
pub const MAX_THREADS: usize = 20;

pub fn issues_fit(issues: &[IssueV1]) -> bool {
    let mut remaining = MAX_MESSAGE_BYTES;
    issues.len() <= MAX_THREADS
        && issues.iter().all(|issue| {
            let headers = [&issue.title, &issue.author, &issue.date];
            valid_issue_id(&issue.id)
                && headers
                    .iter()
                    .all(|s| !s.trim().is_empty() && s.len() <= MAX_HEADER_BYTES)
                && headers
                    .into_iter()
                    .chain([&issue.id, &issue.text])
                    .all(|s| {
                        if s.len() > remaining {
                            return false;
                        }
                        remaining -= s.len();
                        let lower = s.to_ascii_lowercase();
                        !lower.contains("https://") && !lower.contains("http://")
                    })
        })
}

/// Headers and text share the thread's original byte allowance.
pub fn messages_fit(messages: &[MessageV1]) -> bool {
    messages.len() <= MAX_MESSAGES
        && messages.iter().all(|message| {
            message.sender.len() <= MAX_HEADER_BYTES && message.date.len() <= MAX_HEADER_BYTES
        })
        && messages
            .iter()
            .map(|message| message.sender.len() + message.date.len() + message.text.len())
            .sum::<usize>()
            <= MAX_MESSAGE_BYTES
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum AnswerV1 {
    Unavailable,
    Retry,
    TooLong,
    Messages(Vec<MessageV1>),
    Threads(Vec<ThreadV1>),
    Issues(Vec<IssueV1>),
    Tools(Vec<CustomToolV1>),
    ToolResult(CustomToolResultV1),
    Pending(String),
    Withdrawn,
    Declined,
    Uncertain,
    NoAccess,
    Reconnect,
    Refused(CustomToolResultV1),
    Changed,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomToolV1 {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomToolResultV1 {
    pub text: String,
}

pub fn valid_tool_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

// Count encoded bytes, including escapes, without copying private arguments.
fn fits(value: &impl Serialize, mut remaining: usize) -> bool {
    struct Budget<'a>(&'a mut usize);
    impl std::io::Write for Budget<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            *self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(std::io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(&mut remaining), value).is_ok()
}

pub fn valid_tool_arguments(arguments: &serde_json::Value) -> bool {
    arguments.is_object() && fits(arguments, 6 * 1024)
}

pub fn tools_fit(tools: &[CustomToolV1]) -> bool {
    let mut names = BTreeSet::new();
    tools.len() <= MAX_CUSTOM_TOOLS
        && tools.iter().all(|tool| {
            valid_tool_name(&tool.name) && names.insert(&tool.name) && tool.input_schema.is_object()
        })
        && fits(&tools, MAX_MESSAGE_BYTES)
}

pub fn tool_result_fit(result: &CustomToolResultV1) -> bool {
    result.text.len() <= MAX_MESSAGE_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn custom_calls_are_bounded_and_cannot_supply_authority() {
        assert!(valid_tool_name("docs.search_v1-2"));
        for name in ["", "a/b", "https://example.org", "a b", &"a".repeat(129)] {
            assert!(!valid_tool_name(name));
        }
        assert!(valid_tool_arguments(&json!({"q":"é".repeat(3068)})));
        assert!(!valid_tool_arguments(&json!({"q":"é".repeat(3069)})));
        assert!(!valid_tool_arguments(&json!([])));
        assert!(
            serde_json::from_value::<ActionV1>(json!({
                "callTool":{"tool":"read","arguments":{},"project":"other"}
            }))
            .is_err()
        );
        let mut tools = vec![CustomToolV1 {
            name: "lookup".into(),
            description: "".into(),
            input_schema: json!({"type":"object"}),
        }];
        assert!(tools_fit(&tools));
        tools[0].description = "x".repeat(MAX_MESSAGE_BYTES);
        assert!(!tools_fit(&tools));
        let many = (0..=MAX_CUSTOM_TOOLS)
            .map(|i| CustomToolV1 {
                name: i.to_string(),
                description: String::new(),
                input_schema: json!({}),
            })
            .collect::<Vec<_>>();
        assert!(tools_fit(&many[..MAX_CUSTOM_TOOLS]));
        assert!(!tools_fit(&many));
        let mut result = CustomToolResultV1 {
            text: "a".repeat(MAX_MESSAGE_BYTES),
        };
        assert!(tool_result_fit(&result));
        result.text.push('!');
        assert!(!tool_result_fit(&result));
    }
}
