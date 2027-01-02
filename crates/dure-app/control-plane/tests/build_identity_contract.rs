use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use dure_control_plane::control_plane_identity;

fn repository_root() -> PathBuf {
    dunce::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")).unwrap()
}

#[test]
fn manifest_rust_identity_and_node_projection_conform() {
    let root = repository_root();
    let manifest_path = root.join("cli/lib/control-plane-build-identity.json");
    let manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    // This platform's build says the shared list, then its own names; Rust
    // and Node must list them in the same order.
    let mut capabilities = manifest["identity"]["capabilities"]
        .as_array()
        .unwrap()
        .clone();
    if let Some(own) = manifest["identity"]["platformCapabilities"][std::env::consts::OS].as_array()
    {
        capabilities.extend(own.iter().cloned());
    }
    let rust = serde_json::to_value(control_plane_identity()).unwrap();
    assert_eq!(rust["buildId"], manifest["currentBuildId"]);
    assert_eq!(rust["apiVersion"], manifest["identity"]["apiVersion"]);
    assert_eq!(rust["kind"], manifest["identity"]["kind"]);
    assert_eq!(rust["capabilities"], json!(capabilities));

    let module = root.join("cli/lib/control-plane-contract.mjs");
    let observed = Command::new("node")
        .args([
            "--input-type=module",
            "--eval",
            "const { pathToFileURL } = await import('node:url'); const contract = await import(pathToFileURL(process.argv[1])); process.stdout.write(JSON.stringify({ currentBuildId: contract.CONTROL_PLANE_BUILD_ID, previousBuildId: contract.PREVIOUS_CONTROL_PLANE_BUILD_ID, apiVersion: contract.CONTROL_PLANE_IDENTITY_API_VERSION, kind: contract.CONTROL_PLANE_IDENTITY_KIND, capabilities: contract.CONTROL_PLANE_CAPABILITIES }));",
        ])
        .arg(&module)
        .output()
        .unwrap();
    assert!(
        observed.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&observed.stdout),
        String::from_utf8_lossy(&observed.stderr)
    );
    let node: Value = serde_json::from_slice(&observed.stdout).unwrap();
    assert_eq!(
        node,
        json!({
            "currentBuildId": manifest["currentBuildId"],
            "previousBuildId": manifest["previousBuildId"],
            "apiVersion": manifest["identity"]["apiVersion"],
            "kind": manifest["identity"]["kind"],
            "capabilities": capabilities
        })
    );
}

#[test]
fn pr_review_waiting_is_shared_but_answering_requires_desktop_peer_verification() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let shared = identity["capabilities"].as_array().unwrap();
    let answer = json!("agent_runtime.pr_review.person_answer.v1");
    assert!(shared.contains(&json!("agent_runtime.pr_review.waiting.v1")));
    assert!(!shared.contains(&answer));
    for os in ["linux", "macos", "windows"] {
        let offered = identity["platformCapabilities"][os]
            .as_array()
            .is_some_and(|caps| caps.contains(&answer));
        // Only macOS can prove the calling app by its signature.
        assert_eq!(offered, os == "macos");
    }
}

/// Only macOS backends run under Dure's session starter and can raise macOS's
/// Local Network prompt (#4060).
#[test]
fn macos_local_network_is_advertised_on_macos_only() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let capability = json!("macos_local_network.v1");
    assert!(
        !identity["capabilities"]
            .as_array()
            .unwrap()
            .contains(&capability)
    );
    for os in ["linux", "macos", "windows"] {
        let offered = identity["platformCapabilities"][os]
            .as_array()
            .is_some_and(|caps| caps.contains(&capability));
        assert_eq!(offered, os == "macos");
    }
}

/// Named where the backend can ask the app, and nowhere else.
#[test]
fn the_apps_answer_is_asked_for_on_macos_and_linux() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let asks = json!(dure_backend_client::APP_ANSWERS_CAPABILITY);
    assert!(!identity["capabilities"].as_array().unwrap().contains(&asks));
    for (os, offered) in [("linux", true), ("macos", true), ("windows", false)] {
        let own = identity["platformCapabilities"][os].as_array();
        assert_eq!(own.is_some_and(|names| names.contains(&asks)), offered);
    }
}

/// Commitments require OS peer verification for writes, available on macOS and Linux.
#[test]
fn commitments_are_advertised_on_macos_and_linux_only() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let cap = json!(dure_app::COMMITMENT_CAPABILITY_V1);
    assert!(!identity["capabilities"].as_array().unwrap().contains(&cap));
    for (os, offered) in [("linux", true), ("macos", true), ("windows", false)] {
        let own = identity["platformCapabilities"][os].as_array();
        assert_eq!(own.is_some_and(|names| names.contains(&cap)), offered);
    }
}

/// Scope card writes require OS socket peer verification, so `agent_scope.v1`
/// is advertised on macOS and Linux only.
#[test]
fn agent_scope_is_advertised_on_macos_and_linux_only() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let cap = json!(dure_app::AGENT_SCOPE_CAPABILITY_V1);
    assert!(!identity["capabilities"].as_array().unwrap().contains(&cap));
    for (os, offered) in [("linux", true), ("macos", true), ("windows", false)] {
        let own = identity["platformCapabilities"][os].as_array();
        assert_eq!(own.is_some_and(|names| names.contains(&cap)), offered);
    }
}

/// Resource reservations require OS peer verification, available on macOS and Linux.
#[test]
fn resource_reservations_are_advertised_on_macos_and_linux_only() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../../cli/lib/control-plane-build-identity.json"
    ))
    .unwrap();
    let identity = &manifest["identity"];
    let cap = json!(dure_app::RESOURCE_RESERVATION_CAPABILITY_V1);
    assert!(!identity["capabilities"].as_array().unwrap().contains(&cap));
    for (os, offered) in [("linux", true), ("macos", true), ("windows", false)] {
        let own = identity["platformCapabilities"][os].as_array();
        assert_eq!(own.is_some_and(|names| names.contains(&cap)), offered);
    }
}

#[test]
fn runtime_lifecycle_is_fully_advertised() {
    let capabilities = &control_plane_identity().capabilities;
    for operation in [
        "agent_runtime.inspect",
        "agent_runtime.hibernate",
        // One request stops an Agent and starts it again on the same
        // conversation, such as after an update.
        "agent_runtime.hibernate.wake_after_stop.v1",
        // That restart can wait for an Agent's scheduled tasks.
        "agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1",
        // That restart can explicitly stop background work left after an ended turn.
        "agent_runtime.hibernate.wake_after_stop.stop_background.v1",
        // That restart can start an Agent whose session already ended, on
        // the conversation its client knows or on a new one.
        "agent_runtime.hibernate.wake_after_stop.ended_conversation.v1",
        "agent_runtime.idle.configure",
        "agent_runtime.idle.inspect",
        "agent_runtime.wake",
        // A sender's message wakes an Agent that rests in its terminal and is
        // given to it in the same request (#3928).
        "agent_runtime.wake.message.v1",
        "agent_runtime.native_rehost.reconcile",
        "agent_runtime.native_resume.publish",
        "agent_runtime.projection.inspect",
        "agent_runtime.repair_intent.inspect.v1",
        "agent_runtime.stop",
        "agent_runtime.remove",
        "agent_runtime.transition",
        // The login an Agent still runs on, chosen while a switch to another
        // waits, keeps it and ends that switch (#3836).
        "agent_runtime.transition.keep_current_login.v1",
        // The activity feed's records say what a prompt waiting on a person
        // waits on, for a subscriber that asks (#3475).
        "agent_conversation.activity.wait.v1",
        // The form that also dates a live compaction (#4421).
        "agent_conversation.activity.compaction.v1",
        // And the one that says why a turn failed (#4550).
        "agent_conversation.activity.failure.v1",
        "agent_conversation.read.selection.v1",
        "agent_conversation.inspect_input.wait.v1",
        // And when an open request began (#4149).
        "agent_conversation.activity.since.v1",
        // `dure runs resume` relaunches a Chat Agent whose provider ended.
        "agent_conversation.recover",
        "agent_conversation.recover.provider_exit.v1",
    ] {
        assert!(
            capabilities.contains(&operation),
            "control-plane build identity does not advertise {operation}",
        );
    }
}
