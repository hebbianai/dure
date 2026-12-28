//! Launch-environment selection for Dure's stdio MCP relay.
//!
//! Providers whose plugins live in a shared folder (`~/.gemini/config/plugins`)
//! rather than a per-launch directory invoke `dure-control-plane mcp-stdio-relay
//! --launch-env <VAR> ...` directly. Inside a Dure launch, the relay replaces
//! itself with the channel's selected server (`exec` on Unix) so no wrapper
//! process remains resident; outside Dure (or when an older plugin on disk owns
//! an older launch), it answers as a stateless MCP server offering no tools and
//! exits when stdin closes.

use super::{MAX_FRAME_BYTES, invalid};
use serde_json::{Value, json};
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

const MAX_ENV_LIST: usize = 16;
const MAX_ENV_NAME_BYTES: usize = 128;
const MAX_LAUNCH_JSON_BYTES: usize = 256 * 1024;
const LAUNCH_ENV_FLAGS: [&str; 5] = [
    "--launch-env",
    "--fallback-env",
    "--fallback-unless-path",
    "--retired-env",
    "--marker-env",
];

pub(super) struct LaunchEnvOptions {
    pub(super) launch_env: String,
    pub(super) fallback_env: Option<String>,
    pub(super) fallback_unless_path: Option<PathBuf>,
    pub(super) retired_env: Vec<String>,
    pub(super) marker_env: Vec<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct SelectedServer {
    pub(super) command: PathBuf,
    pub(super) args: Vec<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum LaunchSelection {
    Selected(SelectedServer),
    NoTools { note: Option<String> },
}

fn valid_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_ENV_NAME_BYTES
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

pub(super) fn uses_launch_env_mode(arguments: &[String]) -> bool {
    arguments
        .iter()
        .any(|argument| LAUNCH_ENV_FLAGS.contains(&argument.as_str()))
}

fn push_unique_env(list: &mut Vec<String>, value: String) -> bool {
    if list.len() < MAX_ENV_LIST && !list.contains(&value) {
        list.push(value);
        true
    } else {
        false
    }
}

impl LaunchEnvOptions {
    pub(super) fn parse(mut arguments: impl Iterator<Item = String>) -> io::Result<Self> {
        let mut launch_env = None;
        let mut fallback_env = None;
        let mut fallback_unless_path = None;
        let mut retired_env: Vec<String> = Vec::new();
        let mut marker_env: Vec<String> = Vec::new();
        while let Some(key) = arguments.next() {
            let value = arguments
                .next()
                .ok_or_else(|| invalid("missing relay argument"))?;
            if key == "--fallback-unless-path" {
                let path = PathBuf::from(&value);
                if value.is_empty()
                    || !path.is_absolute()
                    || fallback_unless_path.replace(path).is_some()
                {
                    return Err(invalid("invalid or duplicate relay fallback path"));
                }
                continue;
            }
            if !valid_env_name(&value) {
                return Err(invalid("invalid relay environment variable name"));
            }
            let valid = match key.as_str() {
                "--launch-env" => launch_env.replace(value).is_none(),
                "--fallback-env" => fallback_env.replace(value).is_none(),
                "--retired-env" => push_unique_env(&mut retired_env, value),
                "--marker-env" => push_unique_env(&mut marker_env, value),
                _ => false,
            };
            if !valid {
                return Err(invalid("invalid or duplicate relay argument"));
            }
        }
        let launch_env =
            launch_env.ok_or_else(|| invalid("missing launch environment variable"))?;
        if fallback_unless_path.is_some() && fallback_env.is_none() {
            return Err(invalid("fallback path requires --fallback-env"));
        }
        if retired_env.contains(&launch_env) || marker_env.contains(&launch_env) {
            return Err(invalid("duplicate relay environment variable"));
        }
        if let Some(fallback) = &fallback_env
            && (fallback == &launch_env
                || retired_env.contains(fallback)
                || marker_env.contains(fallback))
        {
            return Err(invalid("duplicate relay environment variable"));
        }
        Ok(Self {
            launch_env,
            fallback_env,
            fallback_unless_path,
            retired_env,
            marker_env,
        })
    }
}

fn is_set(value: Option<&OsStr>) -> bool {
    value.is_some_and(|entry| !entry.is_empty())
}

fn parse_selected_server(variable: &str, raw: &OsStr) -> io::Result<SelectedServer> {
    let invalid_server = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Dure orchestration: {variable} does not name a server"),
        )
    };
    let text = raw.to_str().ok_or_else(invalid_server)?;
    if text.len() > MAX_LAUNCH_JSON_BYTES {
        return Err(invalid_server());
    }
    let launch: Value = serde_json::from_str(text).map_err(|_| invalid_server())?;
    if launch.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(invalid_server());
    }
    let mcp = launch
        .get("mcp")
        .and_then(Value::as_object)
        .ok_or_else(invalid_server)?;
    let command = mcp
        .get("command")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty() && Path::new(path).is_absolute())
        .ok_or_else(invalid_server)?;
    let args = mcp
        .get("args")
        .and_then(Value::as_array)
        .ok_or_else(invalid_server)?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned).ok_or_else(invalid_server))
        .collect::<io::Result<Vec<_>>>()?;
    Ok(SelectedServer {
        command: PathBuf::from(command),
        args,
    })
}

pub(super) fn select_server(
    options: &LaunchEnvOptions,
    env: impl Fn(&str) -> Option<OsString>,
    path_exists: impl Fn(&Path) -> bool,
) -> io::Result<LaunchSelection> {
    if let Some(retired) = options
        .retired_env
        .iter()
        .find(|name| is_set(env(name).as_deref()))
    {
        return Ok(LaunchSelection::NoTools {
            note: Some(format!(
                "Dure orchestration: {retired} is set, so this launch uses an older plugin version and this server offers no tools.\n"
            )),
        });
    }
    // Check an older launch variable before the current one so a nested older
    // launch selects its own inbox rather than an inherited v2 variable. When
    // the older plugin is still on disk, stay inert so agy never gets two
    // servers; when migration removed the older plugin before agy started,
    // serve the older launch's server here so that session keeps its inbox.
    if let Some(fallback) = &options.fallback_env
        && let Some(raw) = env(fallback).filter(|value| !value.is_empty())
    {
        if let Some(older_plugin) = &options.fallback_unless_path
            && path_exists(older_plugin)
        {
            return Ok(LaunchSelection::NoTools {
                note: Some(format!(
                    "Dure orchestration: {fallback} is set, so this launch uses an older plugin version and this server offers no tools.\n"
                )),
            });
        }
        return parse_selected_server(fallback, &raw).map(LaunchSelection::Selected);
    }
    let Some(raw) = env(&options.launch_env).filter(|value| !value.is_empty()) else {
        let note = options
            .marker_env
            .iter()
            .find(|name| is_set(env(name).as_deref()))
            .map(|marker| {
                format!(
                    "Dure orchestration: {marker} is set but {} is not, so this server offers no tools.\n",
                    options.launch_env
                )
            });
        return Ok(LaunchSelection::NoTools { note });
    };
    parse_selected_server(&options.launch_env, &raw).map(LaunchSelection::Selected)
}

fn invalid_request() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": { "code": -32600, "message": "Invalid Request" }
    })
}

fn answer_entry(message: &Value) -> Option<Value> {
    let Some(object) = message.as_object() else {
        return Some(invalid_request());
    };
    let id = object.get("id")?;
    let reply = match object.get("method").and_then(Value::as_str) {
        Some("initialize") => {
            let protocol_version = object
                .get("params")
                .and_then(Value::as_object)
                .and_then(|params| params.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": protocol_version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "dure-orchestration", "version": "1" }
                }
            })
        }
        Some("tools/list") => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": [] }
        }),
        Some("ping") => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "Method not found" }
        }),
    };
    Some(reply)
}

fn answer_message(message: &Value) -> Option<Value> {
    if let Some(entries) = message.as_array() {
        if entries.is_empty() {
            return Some(invalid_request());
        }
        let replies: Vec<Value> = entries.iter().filter_map(answer_entry).collect();
        if replies.is_empty() {
            None
        } else {
            Some(Value::Array(replies))
        }
    } else {
        answer_entry(message)
    }
}

fn read_bounded_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return Ok(!line.is_empty());
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if line.len() + count > MAX_FRAME_BYTES {
            return Err(invalid("MCP frame exceeds its byte limit"));
        }
        line.extend_from_slice(&available[..count]);
        input.consume(count);
        if newline.is_some() {
            return Ok(true);
        }
    }
}

pub(super) fn serve_no_tools(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut line = Vec::new();
    while read_bounded_line(&mut input, &mut line)? {
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let reply = match serde_json::from_slice::<Value>(&line) {
            Ok(message) => answer_message(&message),
            Err(_) => Some(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": "Parse error" }
            })),
        };
        if let Some(reply) = reply {
            let bytes = serde_json::to_vec(&reply)?;
            if bytes.len() >= MAX_FRAME_BYTES {
                return Err(invalid("MCP frame exceeds its byte limit"));
            }
            if let Err(error) = output
                .write_all(&bytes)
                .and_then(|()| output.write_all(b"\n"))
                .and_then(|()| output.flush())
            {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(error);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn exec_selected(server: &SelectedServer) -> io::Result<()> {
    use std::os::unix::process::CommandExt;

    let error = std::process::Command::new(&server.command)
        .args(&server.args)
        .exec();
    Err(io::Error::new(
        error.kind(),
        format!("Dure could not start its orchestration server: {error}"),
    ))
}

#[cfg(not(unix))]
fn exec_selected(server: &SelectedServer) -> io::Result<()> {
    let status = std::process::Command::new(&server.command)
        .args(&server.args)
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Dure could not start its orchestration server: {error}"),
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        std::process::exit(status.code().unwrap_or(1));
    }
}

pub(super) fn run_from_arguments(arguments: impl Iterator<Item = String>) -> io::Result<()> {
    let options = LaunchEnvOptions::parse(arguments)?;
    match select_server(
        &options,
        |name| std::env::var_os(name),
        |path| std::fs::symlink_metadata(path).is_ok(),
    )? {
        LaunchSelection::Selected(server) => exec_selected(&server),
        LaunchSelection::NoTools { note } => {
            if let Some(note) = note {
                let _ = io::stderr().write_all(note.as_bytes());
            }
            let stdin = io::stdin();
            let stdout = io::stdout();
            serve_no_tools(stdin.lock(), stdout.lock())
        }
    }
}
