//! Hmux owns this process and an Agent Client Protocol (ACP) agent's stdio
//! across control-plane connections (#1925), as [`crate::stdio_connection_driver`]
//! runs it. The agent keeps the conversation, and a control plane that
//! connects again replays it from the agent (`session/load`); the driver
//! keeps only what that replay can't give: how each prompt it sent ended, and
//! the agent's requests nobody has answered yet ([`relay`]). Nothing in it is
//! specific to one agent.
//!
//! The control plane speaks the agent's JSON-RPC messages, plus:
//! - `session/prompt` carries a `clientMessageId`, which the driver keeps
//!   and takes off before the agent sees the prompt;
//! - `_dure/prompt_status` says what became of the prompt with a
//!   `clientMessageId`: `missing`, `pending`, or `answered` with its answer;
//! - `_dure/steer` adds a prompt to the turn that the prompt with a
//!   `joinsClientMessageId` began, whose answer then waits for both;
//! - `_dure/open_requests` lists the agent's requests nobody has answered.

use std::ffi::OsString;

mod relay;
use relay::Allowed;
pub(crate) use relay::{OPEN_REQUESTS_METHOD, PROMPT_STATUS_METHOD, STEER_METHOD};
#[cfg(test)]
mod tests;

pub async fn run_from_arguments(
    arguments: impl Iterator<Item = OsString>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut arguments = arguments.peekable();
    let mut allowed = Allowed::default();
    if arguments.next_if(|flag| flag == "--allow").is_some() {
        let value = arguments.next().and_then(|value| value.into_string().ok());
        allowed = value
            .and_then(|value| Allowed::parse(&value))
            .ok_or("the ACP driver allows edits or everything")?;
    }
    let relay = relay::AcpRelay::allowing(allowed);
    crate::stdio_connection_driver::run("ACP agent", arguments, relay).await
}
