//! The MCP servers a person added in one account, and copying one to another.
//!
//! A server can hold a token, and Dure can't tell which of its values is one.
//! So no value of a server leaves this file: what is shown of it is its name,
//! its program or host, and the places where it holds values.

use super::own_settings::{DURES_SERVER, as_text};
use super::{
    CHANGED_MEANWHILE, DiskFault, FaultInjection, FileGeneration, MERGES, OverlayTransaction,
    SettingsKeeper, atomic_replace_regular_file, kept_settings, lock_profile, read_settings_file,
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
    /// The program's name and how many arguments it gets. The name is empty
    /// when the command could have something else in it.
    Command { text: String, argument_count: usize },
    /// The address's host, with the same exception.
    Address { text: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPlace {
    /// The setting, such as `env`, empty when that is no name either.
    pub place: String,
    /// The names in it, when it is a table, without those that are no names.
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
        let others = match other {
            Some(other) => {
                let content = read_settings_file(&other.join(CONFIG))?;
                let content = content.as_ref().map(|(content, _)| content.as_slice());
                servers(&self.settings(other, content)?)
            }
            None => Table::new(),
        };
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
        crate::require_multiple_accounts()?;
        self.copy_settings(from, to, chosen)
    }

    pub(super) fn copy_settings(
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
        let path = to.join(CONFIG);
        let mut tries = 0;
        loop {
            let before = read_settings_file(&path)?;
            let content = before.as_ref().map(|(content, _)| content.as_slice());
            let has = servers(&self.settings(&to, content)?);
            let (mut copied, added) = self.choose(&own, &has, chosen);
            if added.is_empty() {
                return Ok(copied);
            }
            match add_servers(&path, before, added) {
                Ok(()) => return Ok(copied),
                // A session of that account has saved its settings meanwhile.
                Err(error) if error.starts_with(CHANGED_MEANWHILE) && tries < MERGES => tries += 1,
                Err(_) => {
                    for it in &mut copied {
                        if it.outcome == CopyOutcome::Copied {
                            it.outcome = CopyOutcome::NotWritten;
                        }
                    }
                    return Ok(copied);
                }
            }
        }
    }

    /// What becomes of each chosen server, and the ones to add.
    fn choose(
        &self,
        own: &Table,
        has: &Table,
        chosen: &[ChosenServer],
    ) -> (Vec<CopiedServer>, Table) {
        let mut added = Table::new();
        let copied = chosen.iter().map(|chosen| {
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
        });
        (copied.collect(), added)
    }

    fn homes_config(&self) -> PathBuf {
        let folder = format!(".{}", self.provider);
        self.platform_home.join(folder).join(CONFIG)
    }

    /// The settings `account`, with `own` in its file, has at its next launch.
    fn settings(&self, account: &Path, own: Option<&[u8]>) -> Result<Table, String> {
        let home = self.homes_config();
        let canonical = home.parent().unwrap_or(&home).to_path_buf();
        let Some((home, _)) = read_settings_file(&home)? else {
            return read_table(own.unwrap_or_default());
        };
        let files = kept_settings::CODEX_FILES;
        let mut keeper = SettingsKeeper::open(files, account, &canonical, DiskFault::default());
        read_table(&keeper.merge(CONFIG, &home, own)?)
    }

    fn own_servers(&self, account: &Path) -> Result<Table, String> {
        let home = read_settings_file(&self.homes_config())?;
        let homes = servers(&read_table(&home.map(|it| it.0).unwrap_or_default())?);
        let own = read_settings_file(&account.join(CONFIG))?;
        let own = own.map(|it| it.0).unwrap_or_default();
        // With a mistake in it nobody knows what the account has.
        read_table(&own)?;
        let mut own = servers(&self.settings(account, Some(&own))?);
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
    "cwd",
    "default_tools_approval_mode",
    "disabled_tools",
    "enabled",
    "enabled_tools",
    "environment_id",
    "name",
    "omit_tools_from",
    "required",
    "scopes",
    "startup_readiness",
    "startup_timeout_ms",
    "startup_timeout_sec",
    "supports_parallel_tool_calls",
    "tool_input_schema_max_bytes",
    "tool_timeout_sec",
];
const PLAIN_OF_OAUTH: &[&str] = &[
    "authorization_server_issuer",
    "callback_port",
    "callback_url",
    "client_id",
    "token_endpoint_auth_method",
];

fn secret_places(server: &Table) -> Vec<SecretPlace> {
    let is = |value: &Value, plain: fn(&str) -> bool| value.as_str().is_some_and(plain);
    let are_variables = |value: &Value| {
        let mut all = value.as_array().into_iter().flatten();
        value.is_array() && all.all(|it| is(it.get("name").unwrap_or(it), is_variable))
    };
    // The entries of a table that hold a value, or everything in another one.
    let entries = |value: &Value, holds: fn(&str, &Value) -> bool| match value {
        Value::Table(table) => {
            let mut held = table.iter().filter(|(name, it)| holds(name, it)).peekable();
            held.peek()?;
            let names = held.map(|(name, _)| name).filter(|name| is_name(name));
            Some(names.cloned().collect())
        }
        Value::Array(list) if list.is_empty() => None,
        _ => Some(Vec::new()),
    };
    let places = server.iter().filter_map(|(name, value)| {
        let nothing = |is_plain: bool| (!is_plain).then(Vec::new);
        let names = match name.as_str() {
            "command" => nothing(is(value, is_plain_program)),
            "url" | "oauth_resource" => nothing(is(value, is_plain_address)),
            "auth" => nothing(is(value, |it| {
                ["oauth", "chatgpt", "ema_auth"].contains(&it)
            })),
            "bearer_token_env_var" => nothing(is(value, is_variable)),
            "env_vars" | "http_headers_helper_env_vars" => nothing(are_variables(value)),
            "env_http_headers" => entries(value, |_, it| !it.as_str().is_some_and(is_variable)),
            "oauth" => entries(value, |name, _| !PLAIN_OF_OAUTH.contains(&name)),
            "tools" => entries(value, |_, tool| !is_plain_tool(tool)),
            name if PLAIN.contains(&name) => None,
            _ => entries(value, |_, _| true),
        };
        let place = if is_name(name) { name.as_str() } else { "" };
        names.map(|names| SecretPlace {
            place: place.into(),
            names,
        })
    });
    places.collect()
}

/// A name as settings, headers and variables have it, and no sentence.
fn is_name(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .chars()
            .all(|it| it.is_ascii_alphanumeric() || "_-".contains(it))
}

/// The name of an environment variable as people write it. A token put there by
/// mistake has small letters or a dash.
fn is_variable(text: &str) -> bool {
    is_name(text)
        && text.chars().all(|it| !it.is_ascii_lowercase() && it != '-')
        && !text.starts_with(|it: char| it.is_ascii_digit())
}

fn is_plain_tool(tool: &Value) -> bool {
    let tool = tool.as_table();
    tool.is_some_and(|tool| {
        tool.iter().all(|(name, value)| match name.as_str() {
            "approval_mode" => value.is_str(),
            "output_token_limit" => value.is_integer(),
            _ => false,
        })
    })
}

fn is_plain_program(command: &str) -> bool {
    !command.is_empty() && program(command) == file_name(command)
}

/// The program's name, and nothing when that could be something else. Of a
/// command that is written as a whole line it is the first word.
fn program(command: &str) -> &str {
    let is_program = |text: &str| {
        (1..=64).contains(&text.len())
            && text
                .chars()
                .all(|it| it.is_ascii_alphanumeric() || "_-.+".contains(it))
    };
    let (word, is_line) = match command.split_once(char::is_whitespace) {
        Some((word, _)) => (word, true),
        None => (command, false),
    };
    let name = file_name(word);
    // A path in a line may go on after the blank.
    let is_path = name != word;
    if is_program(name) && !word.contains([':', '=', '@', '?', '#', '%']) && !(is_line && is_path) {
        name
    } else {
        windows_program(command)
            .filter(|name| is_program(name))
            .unwrap_or_default()
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// The program of a path with a drive, `C:\Tools\npx.cmd`.
fn windows_program(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(|it: char| it.is_ascii_alphabetic())?;
    let rest = rest.strip_prefix(":\\")?;
    (!rest.contains(['/', ':', '=', '@', '%'])).then(|| file_name(rest))
}

/// An address's host with its port, and nothing when a login or something else
/// could be in its place: `https://user:pass/word@host` has `user:pass` there.
fn host(address: &str) -> &str {
    let rest = address.strip_prefix("https://");
    let rest = rest
        .or_else(|| address.strip_prefix("http://"))
        .unwrap_or_default();
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, "1"));
    let is_host = !name.is_empty()
        && name
            .chars()
            .all(|it| it.is_ascii_alphanumeric() || "-.".contains(it))
        && (1..=5).contains(&port.len())
        && port.chars().all(|it| it.is_ascii_digit());
    if is_host && !path.contains('@') {
        host
    } else {
        ""
    }
}

/// Whether an address is a host and a path of plain words, with no login and
/// no parameter. Digits are in keys, so only a version such as `v1` has any.
fn is_plain_address(address: &str) -> bool {
    let host = host(address);
    let path = address
        .split_once("://")
        .and_then(|(_, rest)| rest.strip_prefix(host));
    let is_word = |word: &str| {
        let word = word.strip_prefix('v').map_or(word, |version| {
            let is_version = version.len() <= 2 && version.chars().all(|it| it.is_ascii_digit());
            if is_version { "" } else { word }
        });
        word.len() <= 20
            && word
                .chars()
                .all(|it| it.is_ascii_alphabetic() || "-_.".contains(it))
    };
    !host.is_empty() && path.is_some_and(|path| path.split('/').all(is_word))
}

/// A server as another account gets it: with no tool approved. A mode that has
/// Codex ask each time goes along.
fn without_approvals(server: &Table) -> Table {
    let mut server = server.clone();
    let always_asks = |mode: &Value| mode.as_str() == Some("prompt");
    server.retain(|name, mode| name != "default_tools_approval_mode" || always_asks(mode));
    if let Some(tools) = server.get_mut("tools").and_then(Value::as_table_mut) {
        for tool in tools.iter_mut().filter_map(|(_, tool)| tool.as_table_mut()) {
            tool.retain(|name, mode| name != "approval_mode" || always_asks(mode));
        }
        tools.retain(|_, tool| !tool.as_table().is_some_and(Table::is_empty));
        if tools.is_empty() {
            server.remove("tools");
        }
    }
    server
}

/// Adds servers to an account's file, which had `before` in it. The caller holds
/// the account's lock.
pub(super) fn add_servers(
    path: &Path,
    before: Option<(Vec<u8>, FileGeneration)>,
    added: Table,
) -> Result<(), String> {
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
    // One the provider's own folder had at the last launch would go at the
    // next one. It is the account's own from now on.
    if let Some(account) = path.parent() {
        kept_settings::forget(account, CONFIG, SERVERS, added.keys())?;
    }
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
            let now = dure_private_files::Entry::at(path).ok();
            let now = now.as_ref().map(FileGeneration::of);
            if now == before.as_ref().map(|(_, generation)| *generation) {
                return Ok(());
            }
            Err(typed_error(
                CHANGED_MEANWHILE,
                format!("{CONFIG} changed meanwhile"),
            ))
        },
    )?;
    // The file is in place. A backup that can't be removed is a leftover.
    let _ = transaction.commit();
    Ok(())
}
