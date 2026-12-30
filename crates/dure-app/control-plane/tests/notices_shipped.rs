//! The program as it ships takes `dure notify` (#1246 S3 PR 10): its phone hub
//! lists `notices.v1` with no switch set, so the CLI and the app go through
//! it. The crate's own tests turn notices on by hand, so only the program
//! itself can show this.

#[path = "../../provider-runtime/src/fixture_files.rs"]
pub mod fixture_files;

#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

#[allow(dead_code)]
#[path = "team_host/backend.rs"]
mod backend;

#[test]
fn the_backend_as_it_ships_takes_notices() {
    let backend = backend::Backend::start();
    let status = backend
        .ask("phone_hub.status", serde_json::json!({}))
        .unwrap();
    let listed = status["features"]
        .as_array()
        .is_some_and(|features| features.iter().any(|feature| feature == "notices.v1"));
    assert!(listed, "{status}");
}
