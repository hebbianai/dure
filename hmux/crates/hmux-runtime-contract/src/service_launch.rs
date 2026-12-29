//! Versioned wire contract for a managed Unix Host's normal-priority detached
//! backend launcher (#4860).
//!
//! A managed session runs at lowered CPU and I/O priority so agent builds do
//! not starve the person's own apps. Its Host stays at normal priority and
//! exposes a private Unix socket via [`HMUX_SERVICE_LAUNCH_SOCKET_ENV`]. When
//! `dure` inside a managed session needs to start `dure-control-plane serve`,
//! it sends a single newline-terminated [`ServiceLaunchRequest`] and receives a
//! newline-terminated [`ServiceLaunchReply`], followed optionally by a
//! [`ServiceLaunchExitNotice`] if the backend exits while the CLI is still
//! connected.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Environment variable set on managed Unix sessions naming the Host's private
/// normal-priority backend launcher socket.
pub const HMUX_SERVICE_LAUNCH_SOCKET_ENV: &str = "HMUX_SERVICE_LAUNCH_SOCKET";

/// Current wire schema version for [`ServiceLaunchRequest`],
/// [`ServiceLaunchReply`], and [`ServiceLaunchExitNotice`].
pub const SERVICE_LAUNCH_SCHEMA_VERSION: u16 = 1;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLaunchRequest {
    pub schema_version: u16,
    pub executable: String,
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub stderr_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ServiceLaunchReply {
    Started {
        #[serde(rename = "schemaVersion")]
        schema_version: u16,
        ok: bool,
        pid: u32,
    },
    Refused {
        #[serde(rename = "schemaVersion")]
        schema_version: u16,
        ok: bool,
        error: String,
    },
}

impl ServiceLaunchReply {
    pub fn started(pid: u32) -> Self {
        Self::Started {
            schema_version: SERVICE_LAUNCH_SCHEMA_VERSION,
            ok: true,
            pid,
        }
    }

    pub fn refused(error: impl Into<String>) -> Self {
        Self::Refused {
            schema_version: SERVICE_LAUNCH_SCHEMA_VERSION,
            ok: false,
            error: error.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLaunchExitNotice {
    pub schema_version: u16,
    pub exited: Option<i32>,
}

impl ServiceLaunchExitNotice {
    pub fn new(exited: Option<i32>) -> Self {
        Self {
            schema_version: SERVICE_LAUNCH_SCHEMA_VERSION,
            exited,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_launch_messages_round_trip_with_schema_version() {
        let request = ServiceLaunchRequest {
            schema_version: SERVICE_LAUNCH_SCHEMA_VERSION,
            executable: "/opt/dure/dure-control-plane".into(),
            argv: vec!["serve".into(), "--home".into(), "/tmp/dure".into()],
            cwd: Some("/tmp".into()),
            env: BTreeMap::from([("PATH".into(), "/usr/bin:/bin".into())]),
            stderr_path: Some("/tmp/start-report".into()),
        };
        let encoded = serde_json::to_string(&request).unwrap();
        assert!(encoded.contains("\"schemaVersion\":1"));
        assert!(encoded.contains("\"stderrPath\":\"/tmp/start-report\""));
        assert_eq!(
            serde_json::from_str::<ServiceLaunchRequest>(&encoded).unwrap(),
            request
        );

        let started = ServiceLaunchReply::started(4242);
        let started_json = serde_json::to_string(&started).unwrap();
        assert!(started_json.contains("\"schemaVersion\":1"));
        assert_eq!(
            serde_json::from_str::<ServiceLaunchReply>(&started_json).unwrap(),
            started
        );

        let refused = ServiceLaunchReply::refused("unsupported");
        let refused_json = serde_json::to_string(&refused).unwrap();
        assert!(refused_json.contains("\"schemaVersion\":1"));
        assert_eq!(
            serde_json::from_str::<ServiceLaunchReply>(&refused_json).unwrap(),
            refused
        );

        let exit = ServiceLaunchExitNotice::new(Some(4));
        let exit_json = serde_json::to_string(&exit).unwrap();
        assert!(exit_json.contains("\"schemaVersion\":1"));
        assert_eq!(
            serde_json::from_str::<ServiceLaunchExitNotice>(&exit_json).unwrap(),
            exit
        );
    }
}
