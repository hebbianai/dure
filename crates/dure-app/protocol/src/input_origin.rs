//! Whose message a turn input is, as the client that sends it says (#2239).

use serde::{Deserialize, Serialize};

/// What a backend declares when it reads the `inputOrigin` member of a
/// request's envelope. A client sends the member only to a backend that
/// declares this, and lists it among the request's required capabilities.
/// An older backend refuses an envelope member it doesn't know.
pub const AGENT_PERSON_INPUT_CAPABILITY_V1: &str = "agent_conversation.person_input.v1";

/// The route a turn input came from, as its client says: only a client the
/// person writes in (the app's composer, and their paired phone through its
/// hub) marks the person's own message.
/// Every other input is unmarked: a teammate's `dure send`, a linked
/// computer's relay, Dure's own notices and warnings, a recovery's resend.
/// It names no authenticated identity: any process of the same user can
/// still send it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInputOriginV1 {
    Person,
}

#[cfg(test)]
mod tests {
    use super::AgentInputOriginV1;

    #[test]
    fn only_the_person_is_a_route_on_the_wire() {
        assert_eq!(
            serde_json::to_value(AgentInputOriginV1::Person).unwrap(),
            "person"
        );
        for other in ["agent", "Person", ""] {
            assert!(serde_json::from_value::<AgentInputOriginV1>(other.into()).is_err());
        }
    }
}
