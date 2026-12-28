use crate::driver::native::diagnostics::Diagnostics;
use hmux_client::SessionFence;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn retains_only_bounded_lifecycle_metadata_not_provider_payloads() {
    let root = tempfile::tempdir().unwrap();
    let mut diagnostics = Diagnostics::open(root.path()).unwrap();
    let fence = SessionFence {
        session_id: "session".into(),
        workspace_id: "workspace".into(),
        runner_principal: "user".into(),
        runner_instance: "runner".into(),
        channel_epoch: 1,
        host_instance_id: "host".into(),
        terminal_epoch: "epoch".into(),
    };
    let payload = json!({"method": "turn/completed", "params": {"threadId": "thread", "turn": {"id": "turn", "items": ["PRIVATE BODY"], "error": "PRIVATE TOKEN"}}});
    for _ in 0..140 {
        diagnostics
            .record(&payload, None, &fence, "ignored")
            .unwrap();
    }
    diagnostics
        .record(
            &json!({"method": "item/agentMessage/delta", "params": {"delta": "PRIVATE BODY"}}),
            None,
            &fence,
            "ignored",
        )
        .unwrap();
    let path = root.path().join("lifecycle.json");
    let bytes = std::fs::read_to_string(&path).unwrap();
    assert!(!bytes.contains("PRIVATE"));
    let entries: Vec<Value> = serde_json::from_str(&bytes).unwrap();
    assert_eq!(entries.len(), 128);
    assert_eq!(entries[127]["sequence"], 140);
    assert_eq!(entries[127]["conversationId"], "thread");
    assert!(dure_private_files::Entry::at(&path).unwrap().owner_only());
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
