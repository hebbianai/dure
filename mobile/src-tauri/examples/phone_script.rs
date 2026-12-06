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

use dure_hub_protocol::frame;
use dure_hub_protocol::hello::{HubHelloAck, HubRequest};
use dure_mobile_lib::hub_client::{attach_tls, dial_relay, handshake_for};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read as _;
use std::process::ExitCode;
use std::time::Duration;

/// How long one dial through the relay may take.
const DIAL_BUDGET: Duration = Duration::from_secs(15);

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
    for step in script.steps {
        let line = run(
            &script.relay,
            &script.server_id,
            &script.fingerprint,
            &script.token,
            step,
        );
        failed |= line.get("error").is_some();
        println!("{line}");
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// One request on its own connection, as the phone sends each.
fn run(relay: &str, server_id: &str, fingerprint: &str, token: &str, step: Step) -> Value {
    let kind = serde_json::to_value(&step.request)
        .ok()
        .and_then(|request| request.get("kind").cloned())
        .unwrap_or(Value::Null);
    let mut frames: Vec<Value> = Vec::new();
    let answered = (|| -> Result<HubHelloAck, String> {
        let transport =
            dial_relay(relay, server_id, DIAL_BUDGET).map_err(|error| error.to_string())?;
        let mut tls =
            attach_tls(transport, fingerprint, "localhost").map_err(|error| error.to_string())?;
        let ack =
            handshake_for(&mut tls, token, step.request).map_err(|error| error.to_string())?;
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
