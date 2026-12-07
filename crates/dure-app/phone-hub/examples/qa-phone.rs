//! A phone for native QA of the process that hosts the hub
//! (`scripts/qa/phone-hub-backend-client.mjs`): the real app, backend and relay
//! protocol, with a script in place of the person holding the phone.
//!
//! - `qa-phone relay`: a relay on loopback. Prints its endpoint and stays.
//! - `qa-phone pair <app data> <relay> <address>`: leaves the app data
//!   directory as an app that hosted its hub and paired one phone does, and
//!   prints the phone.
//! - `qa-phone ask <phone> <request> [<file>]`: asks the hub as that phone,
//!   through the relay. All are JSON, as printed by `pair` and as in
//!   `dure_hub_protocol::hello::HubRequest` and
//!   `dure_hub_protocol::session_file::SessionFile`. Prints the answer.

use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::session_file;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::{identity, test_phone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::error::Error;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Phone {
    relay: String,
    server_id: String,
    fingerprint: String,
    token: String,
}

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["relay"] => {
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            println!("{}", listener.local_addr()?);
            dure_relay::serve(&listener, &Arc::new(dure_relay::Relay::new()));
            Ok(())
        }
        ["pair", app_data, relay, address] => {
            let phone = pair(Path::new(app_data), relay, address)?;
            println!("{}", serde_json::to_string(&phone)?);
            Ok(())
        }
        ["ask", phone, request, ref file @ ..] if file.len() <= 1 => {
            let phone: Phone = serde_json::from_str(phone)?;
            let request: HubRequest = serde_json::from_str(request)?;
            let (_, mut stream) = test_phone::ask(
                &phone.relay,
                &phone.server_id,
                &phone.fingerprint,
                &phone.token,
                request,
            )?;
            if let [file] = file {
                session_file::write_file(&mut stream, &serde_json::from_str(file)?)?;
            }
            println!("{}", test_phone::answer::<Value>(&mut stream)?);
            Ok(())
        }
        _ => Err(
            "usage: qa-phone relay | pair <app data> <relay> <address> | ask <phone> <request> [<file>]"
                .into(),
        ),
    }
}

fn pair(app_data: &Path, relay: &str, address: &str) -> Result<Phone, Box<dyn Error>> {
    let certificate = identity::load_or_create_certificate(app_data)?;
    let server_id = identity::load_or_create_server_id(app_data)?;
    let device = DeviceRegistry::new(app_data).register("QA phone".to_string())?;
    // What the app writes when the person turns its hub on
    // (`src-tauri/src/hub/autostart.rs`).
    let record = json!({
        "hub_autostart_version": 1,
        "address": address,
        "relay_endpoint": relay,
    });
    std::fs::write(
        app_data.join("hub-autostart.json"),
        serde_json::to_vec_pretty(&record)?,
    )?;
    Ok(Phone {
        relay: relay.to_string(),
        server_id,
        fingerprint: certificate.fingerprint(),
        token: device.token,
    })
}
