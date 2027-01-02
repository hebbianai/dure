//! The app's and backend's own connection to a real server, from Windows. Throwaway.
use dure_backend_client::{
    PersistentConnection, RuntimeConfig, parse_response, pinned_keys_of, request_id, required_capabilities,
    run_script_pinned_to, selected_profile, serialize_request,
};
use tokio::time::{Duration, Instant};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (home, id) = (args.next().unwrap(), args.next().unwrap());
    let config = RuntimeConfig::default();
    let selected = match selected_profile(home.as_ref(), &config, Some(&id)) {
        Ok(selected) => selected,
        Err(error) => return println!("FAIL select {} {}", error.code(), error.message()),
    };
    let needs = required_capabilities(&selected, "backend.connection.persistent").unwrap();
    let soon = || Instant::now() + Duration::from_secs(15);
    let started = Instant::now();
    let mut connection = match PersistentConnection::connect(&selected, &config, soon()).await {
        Ok(connection) => connection,
        Err(error) => return println!("FAIL connect {} {}", error.code(), error.message()),
    };
    let body = serde_json::json!({ "schemaVersion": 1 });
    let mut times = Vec::new();
    for _ in 0..50 {
        let at = Instant::now();
        let request = request_id().unwrap();
        let line = serialize_request(&selected, &request, "backend.ping", &body, &needs, None).unwrap();
        let answer = connection.exchange(&line, soon()).await;
        match answer.and_then(|line| parse_response(&line, &request, &selected, &needs)) {
            Ok(answer) => assert_eq!(answer.backend_generation, selected.profile.expected.generation),
            Err(error) => return println!("FAIL ask {} {}", error.code(), error.message()),
        }
        connection.release_startup_materials();
        times.push(at.elapsed().as_millis());
    }
    connection.close().await;
    println!("ok   50 requests on one connection: first {} ms, slowest later {} ms, in all {} ms", times[0], times[1..].iter().max().unwrap(), started.elapsed().as_millis());
    let mut opened = Vec::new();
    for _ in 0..20 {
        let at = Instant::now();
        match PersistentConnection::connect(&selected, &config, soon()).await {
            Ok(mut connection) => {
                let request = request_id().unwrap();
                let line = serialize_request(&selected, &request, "backend.ping", &body, &needs, None).unwrap();
                if let Err(error) = connection.exchange(&line, soon()).await {
                    return println!("FAIL again {} {}", error.code(), error.message());
                }
                connection.close().await;
            }
            Err(error) => return println!("FAIL reconnect {} {}", error.code(), error.message()),
        }
        opened.push(at.elapsed().as_millis());
    }
    opened.sort_unstable();
    println!("ok   20 connections: middle {} ms, slowest {} ms", opened[10], opened[19]);
    match pinned_keys_of(&selected) {
        Ok(keys) => match run_script_pinned_to(&selected, &config, soon(), &keys[0], "echo from the server\n").await {
            Ok(said) => println!("ok   a script there: {}", said.trim()),
            Err(error) => println!("FAIL script {} {}", error.code(), error.message()),
        },
        Err(error) => println!("FAIL keys {} {}", error.code(), error.message()),
    }
}
