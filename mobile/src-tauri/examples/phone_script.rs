//! A scripted phone: it reaches a paired hub the way the phone app does, through
//! a relay with the hub's certificate pinned (`hub_client`), sends each request
//! of a script, and prints what the hub answered as one JSON line per request.
//!
//! The phone-to-hub harness drives it (`scripts/qa/phone-hub-harness.mjs`), so
//! whichever process hosts the hub, the phone it is checked against is the
//! phone's own transport.
//!
//! ```sh
//! cargo run --example phone_script < script.json
//! ```
//!
//! The script names the hub as a pairing does, and each request in its wire
//! form (`dure_hub_protocol::hello::HubRequest`):
//!
//! ```json
//! {"relay": "127.0.0.1:8787", "serverId": "…", "fingerprint": "SHA256:…",
//!  "token": "…", "steps": [{"request": {"kind": "catalog"}},
//!  {"request": {"kind": "conversation_watch_v1", …}, "frames": 2}]}
//! ```
//!
//! A step reads `frames` answers (one when absent), each a frame holding one
//! JSON document. It prints `{"ack": …, "frames": [...]}`, or `{"error": …}`
//! with what arrived before the failure.
//!
//! A `stage_session_file_v1` step also has the `file` it sends
//! (`dure_hub_protocol::session_file::SessionFile`).
//!
//! An `attach` step names the terminal to open on that box, as the phone's
//! terminal screen opens it:
//!
//! ```json
//! {"request": {"kind": "attach", "writable": true, "box_id": "…"},
//!  "terminal": {"session": "…", "columns": 50, "input": "echo hi\r",
//!  "expect": "hi", "holdMs": 1000, "leave": "vanish"}}
//! ```
//!
//! It answers with the screen's text once `expect` is on it, stays attached
//! for `holdMs`, and then leaves: `detach` says so to the session, `vanish`
//! closes the connection without a word, like a phone that lost its network.

use dure_hub_protocol::frame;
use dure_hub_protocol::hello::{HubHelloAck, HubRequest};
use dure_hub_protocol::session_file::{self, SessionFile};
use dure_mobile_lib::catalog::RemoteSession;
use dure_mobile_lib::hub_client::{
    attach_tls, dial_relay, fetch_catalog, handshake_for, open_transport,
};
use dure_mobile_lib::relay::open_relayed_terminal_surface;
use hmux_client::{TerminalSurfaceAccess, TerminalSurfaceEvent};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read as _;
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// The address a pairing would name. The phone reaches the hub through the
/// relay, so only the TLS server name comes from it.
const ENDPOINT: &str = "localhost:1";

/// How long one dial through the relay may take.
const DIAL_BUDGET: Duration = Duration::from_secs(15);

/// How long a terminal may take to show what a step expects of it.
const TERMINAL_BUDGET: Duration = Duration::from_secs(15);

/// The largest answer a step reads: the largest document the hub sends.
const MAX_ANSWER_BYTES: usize = frame::MAX_CATALOG_BYTES;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Script {
    relay: String,
    server_id: String,
    fingerprint: String,
    token: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    request: HubRequest,
    #[serde(default = "one")]
    frames: usize,
    /// Sent once the hub acknowledged the phone.
    file: Option<SessionFile>,
    /// For an `attach` request.
    terminal: Option<Terminal>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Terminal {
    session: String,
    columns: Option<u32>,
    input: Option<String>,
    #[serde(default)]
    expect: String,
    #[serde(default)]
    hold_ms: u64,
    leave: Leave,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Leave {
    Detach,
    Vanish,
}

fn one() -> usize {
    1
}

fn main() -> ExitCode {
    let mut input = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut input) {
        eprintln!("phone_script: could not read the script: {error}");
        return ExitCode::from(2);
    }
    let script: Script = match serde_json::from_str(&input) {
        Ok(script) => script,
        Err(error) => {
            eprintln!("phone_script: the script is not readable: {error}");
            return ExitCode::from(2);
        }
    };
    let mut failed = false;
    let hub = Hub {
        relay: script.relay,
        server_id: script.server_id,
        fingerprint: script.fingerprint,
        token: script.token,
    };
    for step in script.steps {
        let line = match step {
            Step {
                request: HubRequest::Attach { writable, box_id },
                terminal: Some(terminal),
                ..
            } => attach(&hub, writable, &box_id, terminal),
            step => ask(&hub, step),
        };
        failed |= line.get("error").is_some();
        println!("{line}");
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The paired hub, as a pairing names it.
struct Hub {
    relay: String,
    server_id: String,
    fingerprint: String,
    token: String,
}

/// One request on its own connection, as the phone sends each.
fn ask(hub: &Hub, step: Step) -> Value {
    let kind = serde_json::to_value(&step.request)
        .ok()
        .and_then(|request| request.get("kind").cloned())
        .unwrap_or(Value::Null);
    let mut frames: Vec<Value> = Vec::new();
    let answered = (|| -> Result<HubHelloAck, String> {
        let transport = dial_relay(&hub.relay, &hub.server_id, DIAL_BUDGET)
            .map_err(|error| error.to_string())?;
        let mut tls = attach_tls(transport, &hub.fingerprint, "localhost")
            .map_err(|error| error.to_string())?;
        let ack =
            handshake_for(&mut tls, &hub.token, step.request).map_err(|error| error.to_string())?;
        if let Some(file) = &step.file {
            session_file::write_file(&mut tls, file)?;
        }
        for _ in 0..step.frames {
            frames
                .push(frame::read(&mut tls, MAX_ANSWER_BYTES).map_err(|error| error.to_string())?);
        }
        Ok(ack)
    })();
    match answered {
        Ok(ack) => json!({
            "kind": kind,
            "ack": {"deviceId": ack.device_id, "deviceLabel": ack.device_label},
            "frames": frames,
        }),
        Err(error) => json!({"kind": kind, "error": error, "frames": frames}),
    }
}

/// One terminal, opened on the session the hub lists and left as `terminal`
/// says.
fn attach(hub: &Hub, writable: bool, box_id: &str, terminal: Terminal) -> Value {
    let session = terminal.session.clone();
    match open_terminal(hub, writable, box_id, terminal) {
        Ok(text) => json!({"kind": "attach", "session": session, "text": text}),
        Err(error) => json!({"kind": "attach", "session": session, "error": error}),
    }
}

fn open_terminal(
    hub: &Hub,
    writable: bool,
    box_id: &str,
    terminal: Terminal,
) -> Result<String, String> {
    let relay = Some((hub.relay.as_str(), hub.server_id.as_str()));
    let (_, catalog) = fetch_catalog(ENDPOINT, relay, &hub.fingerprint, &hub.token)
        .map_err(|error| error.to_string())?;
    let row = catalog
        .sessions
        .iter()
        .find(|row| row.box_id == box_id && row.session_id == terminal.session)
        .ok_or("the hub does not list this session on this box")?;
    // The phone's screen hands the row it listed to the attach the same way.
    let session: RemoteSession = serde_json::to_value(row)
        .and_then(serde_json::from_value)
        .map_err(|error| error.to_string())?;
    let access = if writable {
        TerminalSurfaceAccess::Writer
    } else {
        TerminalSurfaceAccess::ReadOnly
    };
    let (transport, interrupt) = open_transport(
        ENDPOINT,
        relay,
        &hub.fingerprint,
        &hub.token,
        writable,
        box_id,
    )
    .map_err(|error| error.to_string())?;
    let mut attachment = open_relayed_terminal_surface(transport, interrupt, &session, access)
        .map_err(|error| error.to_string())?;
    let surface = &mut attachment.surface;
    if let Some(columns) = terminal.columns {
        let rows = surface.current_frame().viewport().viewport_rows;
        surface
            .send_resize_confirmed(columns, rows, TERMINAL_BUDGET)
            .map_err(|error| error.to_string())?;
    }
    if let Some(input) = terminal.input {
        surface
            .send_text_confirmed(input, TERMINAL_BUDGET)
            .map_err(|error| error.to_string())?;
    }
    let deadline = Instant::now() + TERMINAL_BUDGET;
    let mut text = surface.current_frame().text().to_string();
    while !text.contains(&terminal.expect) {
        if let TerminalSurfaceEvent::Frame(frame) = surface
            .read_event_before(deadline)
            .map_err(|error| format!("the terminal never showed it: {error}; it shows {text:?}"))?
        {
            text = frame.text().to_string();
        }
    }
    std::thread::sleep(Duration::from_millis(terminal.hold_ms));
    match terminal.leave {
        Leave::Detach => attachment
            .surface
            .detach()
            .map_err(|error| error.to_string())?,
        Leave::Vanish => attachment.interrupt.interrupt(),
    }
    Ok(text)
}
