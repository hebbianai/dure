#[path = "../src/client_link"]
#[allow(dead_code, reason = "delivery also spends a separate per-relay budget")]
mod client_link {
    mod budget;
    #[path = "message/kind.rs"]
    mod message;

    pub(crate) use budget::{Budgets, Rates, RelayRecipients};
    pub(crate) use message::Kind;
}

mod workflow_tests {
    mod client_link_budget_tests;
}
