use serde::{Deserialize, Serialize};

pub(crate) mod accepted;
pub(crate) mod command;
pub(crate) mod known_hosts;
mod liveness;
// It reaches the hub, which the Windows build has none of.
#[cfg(unix)]
pub(crate) mod phone;
pub(crate) mod refusal;
pub(crate) mod route;
pub(crate) mod trust;
pub(crate) mod target;
pub(crate) mod host_location;
pub mod directory;
pub(crate) mod files;
pub use command::exec_once;
pub(crate) use command::{
    exec_once_within, upload, ExecBudget, ExecBudgetName, UploadCheck, DEFAULT_BUDGET,
};
#[cfg(all(test, unix))]
mod route_tests;
#[cfg(test)]
mod sftp_pool_tests;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshOptions {
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    /// "auto" (agent + default keys) | "password" | "key"
    pub auth: Option<String>,
    /// OS credential store account. `password` is only a legacy migration
    /// fallback and is never written by current frontends.
    pub secret_id: Option<String>,
    pub password: Option<String>,
    pub key_path: Option<String>,
    /// Whether a phone asked for what is done there: the person's SSH agent
    /// then signs nothing. A request never says so itself.
    #[serde(skip)]
    pub(crate) for_phone: bool,
    #[serde(default)]
    pub host_key_fingerprints: Vec<String>,
    /// The `~/.ssh/config` alias the Host was registered from, whose
    /// `ProxyJump` or `ProxyCommand` route the connection follows.
    pub ssh_config_alias: Option<String>,
    /// The known_hosts name of the machine that alias led to when the Host was
    /// saved.
    pub known_hosts_name: Option<String>,
    /// How the alias reached it then ([`hmux_ssh_transport::RouteDigest`]).
    #[serde(default)]
    pub route_digest: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// How long a session's blocking steps may take, its key exchange included:
/// through a route, that also covers the proxy reaching the endpoint.
pub(crate) const SESSION_TIMEOUT_MS: u32 = 20_000;
