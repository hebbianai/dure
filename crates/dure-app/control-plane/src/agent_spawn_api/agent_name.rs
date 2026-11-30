//! Whether the caller gave a Run's Agent name, the fact clients title an
//! Agent by, and the names Dure makes up itself.

use dure_app::AgentSpawnPreviewRequestV1;
use sha2::{Digest, Sha256};

/// The retry keys of Runs the app's Add Agent starts. It names the Agent
/// from its own count of the project's Agents, which no Run records.
const APP_ADD_AGENT_KEY_PREFIX: &str = "add-agent:";

/// A name Dure makes up for the Run under `idempotency_key`: `prefix`, then
/// the first 12 hex digits of the key's SHA-256. Every producer that names
/// a Run itself from its key does it this way: schedule occurrences,
/// workflow steps, and (`defaultAgentRunName` in `cli/lib/agent-run.mjs`)
/// `dure run`, `dure runs resume` and Slack threads.
pub(crate) fn made_up_agent_name(prefix: &str, idempotency_key: &str) -> String {
    format!("{prefix}-{}", key_digest(idempotency_key))
}

fn key_digest(idempotency_key: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(idempotency_key.as_bytes()));
    digest[..12].to_owned()
}

/// Whether the caller gave the Run's Agent name. A Run records it since
/// `agent_spawn.agent_name_supplied.v1`. One that does not, such as every
/// Run started before it, shows it all the same: a name Dure made up from
/// the Run's key ends in that key's digest ([`made_up_agent_name`]), and
/// the app's Add Agent names its Runs itself. Any other name was given.
pub(super) fn agent_name_supplied(request: &AgentSpawnPreviewRequestV1) -> bool {
    request.agent_name_supplied
        || !(request
            .idempotency_key
            .starts_with(APP_ADD_AGENT_KEY_PREFIX)
            || request
                .agent_name
                .ends_with(&format!("-{}", key_digest(&request.idempotency_key))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../testdata/dure-made-up-agent-names-v1.json");

    #[test]
    fn names_the_cli_makes_up_end_in_the_key_digest() {
        let vectors: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
        let cases = vectors["madeUpAgentNames"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let (key, name) = (
                case["idempotencyKey"].as_str().unwrap(),
                case["agentName"].as_str().unwrap(),
            );
            assert!(
                name.ends_with(&format!("-{}", key_digest(key))),
                "{name} for {key}"
            );
        }
    }

    #[test]
    fn made_up_names_keep_the_names_producers_gave_before() {
        // Schedule occurrences and workflow steps named their Runs inline
        // before they shared this function.
        let key = "schedule-run-0123";
        let digest = format!("{:x}", Sha256::digest(key.as_bytes()));
        assert_eq!(
            made_up_agent_name("scheduled", key),
            format!("scheduled-{digest}")[..22]
        );
        assert_eq!(
            made_up_agent_name("workflow", key),
            format!("workflow-{}", &digest[..12])
        );
    }
}
