//! The SSH reference catalog through the app's own transport state: two real
//! SSH profiles keep their native authority apart. The catalog's own checks
//! are `dure-backend-client`'s tests.
use std::path::PathBuf;

use serde_json::Value;

use crate::dure_backend_transport::{DureBackendRouteV1, DureBackendTransportState, RuntimeConfig};

#[tokio::test]
#[ignore = "requires scripts/qa/backend-ssh-profile-isolation-smoke.mjs --tauri"]
async fn real_ssh_profiles_keep_native_authority_isolated() {
    let root = PathBuf::from(
        std::env::var_os("DURE_QA_BACKEND_SSH_ROOT").expect("run the owned loopback SSH fixture"),
    );
    let catalog: Value =
        serde_json::from_slice(&std::fs::read(root.join("backend-profiles.json")).unwrap())
            .unwrap();
    let profiles = catalog["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 2);
    for profile in profiles {
        assert_eq!(profile["transport"]["host"], "127.0.0.1");
        assert_eq!(profile["transport"]["endpoint"]["host"], "127.0.0.1");
    }
    let state = DureBackendTransportState {
        config: RuntimeConfig {
            ssh_command: PathBuf::from("/usr/bin/ssh"),
            ..RuntimeConfig::default()
        },
        ..DureBackendTransportState::default()
    };
    let mut results = Vec::new();
    for _ in 0..3 {
        for id in ["remote-a", "remote-b"] {
            let result = state
                .request(
                    &root,
                    &DureBackendRouteV1::Selected {
                        profile_id: Some(id.into()),
                    },
                    "client_view.authority.read",
                    serde_json::json!({ "schemaVersion": 1 }),
                    None,
                )
                .await;
            results.push((id, result));
        }
    }
    state.close().await;
    for (id, result) in results {
        let result = result.unwrap();
        assert_eq!(result.backend_id, id);
        assert_eq!(result.result["selectedBackend"], id);
    }
}
