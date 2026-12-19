//! The MCP servers a person added in one account, and copying one to another.
//!
//! A server can hold a token, and Dure can't tell which of its values is one.
//! So no value of a server leaves this file: what is shown of it is its name,
//! its program or host, and the places where it holds values.

use super::own_settings::{DURES_SERVER, as_text};
use super::{
    DiskFault, FaultInjection, FileGeneration, OverlayTransaction, SettingsKeeper,
    atomic_replace_regular_file, kept_settings, lock_profile, read_settings_file,
    require_owned_real_directory, typed_error,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

const CONFIG: &str = "config.toml";
const SERVERS: &str = "mcp_servers";

/// What Dure shows of a server of an account's own.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountServer {
    pub name: String,
    pub runs: ServerRuns,
    /// Where it holds values that may be secret.
    pub secret_places: Vec<SecretPlace>,
    /// Another one once anything in the server changes. It is made with a key,
    /// so it tells nothing about what is in the server.
    pub revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerRuns {
    /// The program's name and how many arguments it gets.
    Command { text: String, argument_count: usize },
    /// The address's host.
    Address { text: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPlace {
    /// The setting, such as `env`.
    pub place: String,
    /// The names in it, when it is a table.
    pub names: Vec<String>,
}

/// A server a person chose, as it was when they were shown it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChosenServer {
    pub name: String,
    pub revision: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopiedServer {
    pub name: String,
    pub outcome: CopyOutcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyOutcome {
    Copied,
    /// The other account has a server of this name, or gets the provider's own.
    AlreadyThere,
    /// It is gone or another one since the person was shown it.
    Changed,
    NotWritten,
}

/// The accounts of one provider whose servers Dure can copy.
pub struct ServerAccounts<'a> {
    provider: &'a str,
    platform_home: &'a Path,
    key: &'a [u8; 32],
}

impl<'a> ServerAccounts<'a> {
    /// None for a provider whose accounts have no servers of their own. `key`
    /// is the process's own, for [`AccountServer::revision`].
    pub fn of(provider: &'a str, platform_home: &'a Path, key: &'a [u8; 32]) -> Option<Self> {
        (provider == "codex").then_some(Self {
            provider,
            platform_home,
            key,
        })
    }

    /// The servers of `account` the provider's own folder doesn't have, without
    /// those `other` has under the same name.
    pub fn list(&self, account: &Path, other: Option<&Path>) -> Result<Vec<AccountServer>, String> {
        let others = other.map(|other| self.settings(other)).transpose()?;
        let others = others.as_ref().map(servers).unwrap_or_default();
        let own = self.own_servers(account)?;
        let shown = own.iter().filter(|(name, _)| !others.contains_key(*name));
        Ok(shown.filter_map(|(name, it)| self.show(name, it)).collect())
    }

    /// Copies the chosen servers of `from` into `to`, all of them or none. An
    /// approval of a server's tools stays behind, so `to` asks again.
    pub fn copy(
        &self,
        from: &Path,
        to: &Path,
        chosen: &[ChosenServer],
    ) -> Result<Vec<CopiedServer>, String> {
        let to = require_owned_real_directory(to, "profile directory")?;
        let name = to.file_name().and_then(|name| name.to_str());
        let (Some(root), Some(name)) = (to.parent(), name) else {
            return Err(typed_error(
                "credential_directory_untrusted",
                "profile has no account root",
            ));
        };
        let _lock = lock_profile(root, name)?;
        let own = self.own_servers(from)?;
        let has = servers(&self.settings(&to)?);
        let mut added = Table::new();
        let mut copied: Vec<_> = chosen
            .iter()
            .map(|chosen| {
                let server = own.get(&chosen.name).and_then(Value::as_table);
                let server = server.filter(|it| self.revision(it) == chosen.revision);
                let outcome = match server {
                    _ if has.contains_key(&chosen.name) => CopyOutcome::AlreadyThere,
                    Some(server) => {
                        added.insert(chosen.name.clone(), without_approvals(server).into());
                        CopyOutcome::Copied
                    }
                    None => CopyOutcome::Changed,
                };
                let name = chosen.name.clone();
                CopiedServer { name, outcome }
            })
            .collect();
        if !added.is_empty() && add_servers(&to.join(CONFIG), added).is_err() {
            let mut lost = copied.iter_mut();
            while let Some(it) = lost.find(|it| it.outcome == CopyOutcome::Copied) {
                it.outcome = CopyOutcome::NotWritten;
            }
        }
        Ok(copied)
    }

    fn homes_config(&self) -> PathBuf {
        let folder = format!(".{}", self.provider);
        self.platform_home.join(folder).join(CONFIG)
    }

    /// The settings `account` has at its next launch.
    fn settings(&self, account: &Path) -> Result<Table, String> {
        let content = |path: &Path| Ok::<_, String>(read_settings_file(path)?.map(|it| it.0));
        let (home, own) = (self.homes_config(), content(&account.join(CONFIG))?);
        let canonical = home.parent().unwrap_or(&home).to_path_buf();
        let Some(home) = content(&home)? else {
            return read_table(&own.unwrap_or_default());
        };
        let files = kept_settings::CODEX_FILES;
        let mut keeper = SettingsKeeper::open(files, account, &canonical, DiskFault::default());
        read_table(&keeper.merge(CONFIG, &home, own.as_deref())?)
    }

    fn own_servers(&self, account: &Path) -> Result<Table, String> {
        let home = read_settings_file(&self.homes_config())?;
        let home = read_table(&home.map(|it| it.0).unwrap_or_default())?;
        let homes = servers(&home);
        let mut own = servers(&self.settings(account)?);
        own.retain(|name, _| !homes.contains_key(name) && name != DURES_SERVER);
        Ok(own)
    }

    fn revision(&self, server: &Table) -> String {
        let content = toml::to_string(server).unwrap_or_default();
        let inner = Sha256::new_with_prefix(self.key).chain_update(content);
        let outer = Sha256::new_with_prefix(self.key).chain_update(inner.finalize());
        format!("{:x}", outer.finalize())
    }

    fn show(&self, name: &str, server: &Value) -> Option<AccountServer> {
        let server = server.as_table()?;
        let text = |name: &str| server.get(name).and_then(Value::as_str);
        let runs = match (text("command"), text("url")) {
            (Some(command), _) => ServerRuns::Command {
                text: program(command).into(),
                argument_count: server
                    .get("args")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len),
            },
            (None, Some(url)) => ServerRuns::Address {
                text: host(url).into(),
            },
            (None, None) => return None,
        };
        Some(AccountServer {
            name: name.into(),
            runs,
            secret_places: secret_places(server),
            revision: self.revision(server),
        })
    }
}

/// A file that has a mistake in it can't be copied from or to.
fn read_table(content: &[u8]) -> Result<Table, String> {
    let table = as_text(content).and_then(|text| toml::from_str(text).ok());
    table.ok_or_else(|| {
        typed_error(
            "credential_overlay_source_invalid",
            format!("{CONFIG} has a mistake in it"),
        )
    })
}

fn servers(settings: &Table) -> Table {
    let servers = settings.get(SERVERS).and_then(Value::as_table);
    servers.cloned().unwrap_or_default()
}

/// Settings of a server that hold no secret: switches, numbers and names. One
/// Dure doesn't know may, so it counts as a place where a value is.
const PLAIN: &[&str] = &[
    "bearer_token_env_var",
    "command",
    "cwd",
    "default_tools_approval_mode",
    "disabled_tools",
    "enabled",
    "enabled_tools",
    "env_http_headers",
    "env_vars",
    "environment_id",
    "http_headers_helper_env_vars",
    "name",
    "oauth_resource",
    "omit_tools_from",
    "required",
    "scopes",
    "startup_readiness",
    "startup_timeout_ms",
    "startup_timeout_sec",
    "supports_parallel_tool_calls",
    "tool_input_schema_max_bytes",
    "tool_timeout_sec",
    "tools",
];
const PLAIN_OF_OAUTH: &[&str] = &[
    "authorization_server_issuer",
    "callback_port",
    "callback_url",
    "client_id",
    "token_endpoint_auth_method",
];

fn secret_places(server: &Table) -> Vec<SecretPlace> {
    let place = |name: &str, value: &Value| {
        let names = match (name, value) {
            ("oauth", Value::Table(oauth)) => {
                let names = oauth
                    .keys()
                    .filter(|it| !PLAIN_OF_OAUTH.contains(&it.as_str()));
                names.cloned().collect()
            }
            ("auth", Value::String(_)) => return None,
            ("command", Value::String(command)) if !command.contains(char::is_whitespace) => {
                return None;
            }
            ("url", Value::String(url)) if is_plain_address(url) => return None,
            (_, Value::Table(entries)) if !PLAIN.contains(&name) => {
                entries.keys().cloned().collect()
            }
            ("command", _) => Vec::new(),
            (name, _) if PLAIN.contains(&name) => return None,
            (_, Value::Array(entries)) if entries.is_empty() => return None,
            _ => Vec::new(),
        };
        let is_empty = names.is_empty() && value.is_table();
        (!is_empty).then(|| SecretPlace {
            place: name.into(),
            names,
        })
    };
    let places = server.iter();
    places
        .filter_map(|(name, value)| place(name, value))
        .collect()
}

/// The program's name. A command that is written as a whole line is cut at its
/// first word, and a variable set in front of it at its name.
fn program(command: &str) -> &str {
    let word = command.split_whitespace().next().unwrap_or_default();
    let word = word.split('=').next().unwrap_or_default();
    word.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// `user:token@host:port/path` after the scheme, without all but the host.
fn host(address: &str) -> &str {
    let rest = address.split_once("://").map_or("", |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    authority.rsplit('@').next().unwrap_or_default()
}

/// Whether an address is a host and a path of short words, with no login, no
/// parameter and nothing long enough to be a key.
fn is_plain_address(address: &str) -> bool {
    let rest = address.split_once("://").map(|(_, rest)| rest);
    rest.is_some_and(|rest| {
        let (_, path) = rest.split_once('/').unwrap_or((rest, ""));
        let is_word = |word: &str| {
            word.len() <= 20
                && word
                    .chars()
                    .all(|it| it.is_ascii_alphanumeric() || "-_.".contains(it))
        };
        !rest.contains(['@', '?', '#', '\\']) && path.split('/').all(is_word)
    })
}

/// A server as another account gets it: with no tool approved.
fn without_approvals(server: &Table) -> Table {
    let mut server = server.clone();
    server.remove("default_tools_approval_mode");
    if let Some(tools) = server.get_mut("tools").and_then(Value::as_table_mut) {
        for tool in tools.iter_mut().filter_map(|(_, tool)| tool.as_table_mut()) {
            tool.remove("approval_mode");
        }
        tools.retain(|_, tool| !tool.as_table().is_some_and(Table::is_empty));
        if tools.is_empty() {
            server.remove("tools");
        }
    }
    server
}

/// Adds `servers` to an account's file. The caller holds the account's lock.
fn add_servers(path: &Path, added: Table) -> Result<(), String> {
    let before = read_settings_file(path)?;
    let content = before.as_ref().map(|(content, _)| content.as_slice());
    let mut settings = read_table(content.unwrap_or_default())?;
    let servers = settings.entry(SERVERS);
    let servers = servers.or_insert_with(|| Table::new().into());
    let Some(servers) = servers.as_table_mut() else {
        return Err(typed_error(
            "credential_overlay_source_invalid",
            format!("{SERVERS} in {CONFIG} is no table"),
        ));
    };
    servers.extend(added);
    let next = toml::to_string(&settings)
        .map_err(|_| typed_error("credential_overlay_io", format!("write {CONFIG}")))?;
    let mut transaction = OverlayTransaction::default();
    atomic_replace_regular_file(
        path,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| {
            file.write_all(next.as_bytes())
                .map_err(|_| typed_error("credential_overlay_io", format!("write {CONFIG}")))
        },
        || {
            let now = std::fs::symlink_metadata(path).ok();
            let now = now.as_ref().map(FileGeneration::from);
            if now == before.as_ref().map(|(_, generation)| *generation) {
                return Ok(());
            }
            Err(typed_error(
                "credential_overlay_source_changed",
                format!("{CONFIG} changed meanwhile"),
            ))
        },
    )?;
    transaction.commit()
}
