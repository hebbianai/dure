//! One count per account. Only gateways without a named login participate.
//! A receipt covers gateways using this protocol, never an idle SSH transport
//! or a gateway started by an older Hmux.

#[cfg(unix)]
mod connection;
#[cfg(unix)]
mod state;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Connections {
    Ended,
    Pending,
    Unchecked,
}

#[cfg(unix)]
pub(crate) use state::{Watch, raise};

#[cfg(not(unix))]
pub(crate) fn raise(_: &std::path::Path, _: std::time::Instant) -> Connections {
    Connections::Unchecked
}

#[cfg(not(unix))]
#[derive(Clone, Default)]
pub(crate) struct Watch {}

#[cfg(not(unix))]
impl Watch {
    pub(crate) fn start() -> Self {
        Self {}
    }

    pub(crate) fn check(&self) {}
}
