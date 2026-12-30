//! Whether a stopped service recorded the installation it restarts from.
//!
//! A filesystem gets its device number when it is mounted, and btrfs, ZFS and
//! overlay mounts can get another one at the next boot. A restart therefore
//! compares the recorded files by path, inode, size, modification time and
//! digest. A running service keeps its exact identity.

use crate::held_process::LocalFileIdentity;
use crate::{
    HmuxToolchainIdentity, LocalExecutableIdentity, ServiceDescriptor, descriptor_hmux_identity,
};

pub(crate) fn descriptor_records_installation(
    descriptor: &ServiceDescriptor,
    control_plane: &LocalExecutableIdentity,
    hmux: &HmuxToolchainIdentity,
) -> bool {
    descriptor
        .control_plane_identity
        .as_ref()
        .is_some_and(|recorded| {
            recorded.without_mount_device() == control_plane.without_mount_device()
        })
        && descriptor_hmux_identity(descriptor).is_some_and(|recorded| {
            recorded.without_mount_devices() == hmux.without_mount_devices()
        })
}

impl LocalExecutableIdentity {
    /// The running program must still be the very file recorded at startup.
    pub(crate) fn file_identity(&self) -> Option<LocalFileIdentity> {
        Some(LocalFileIdentity {
            device: self.executable_device.parse().ok()?,
            inode: self.executable_inode.parse().ok()?,
        })
    }

    fn without_mount_device(&self) -> Self {
        Self {
            executable_device: String::new(),
            ..self.clone()
        }
    }
}

impl HmuxToolchainIdentity {
    fn without_mount_devices(&self) -> Self {
        Self {
            executable_device: String::new(),
            runtime_executable_device: String::new(),
            discovery_device: String::new(),
            ..self.clone()
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::{BACKEND_ID, SERVICE_DESCRIPTOR_SCHEMA_VERSION, control_plane_build_id};

    fn control_plane() -> LocalExecutableIdentity {
        LocalExecutableIdentity {
            executable_path: PathBuf::from("/opt/dure/bin/dure-control-plane"),
            executable_device: "41".into(),
            executable_inode: "7".into(),
            executable_size: "1024".into(),
            executable_modified: "1700000000:5".into(),
            executable_sha256: "a".repeat(64),
        }
    }

    fn hmux() -> HmuxToolchainIdentity {
        HmuxToolchainIdentity {
            executable_path: PathBuf::from("/opt/dure/bin/hmux"),
            executable_device: "41".into(),
            executable_inode: "8".into(),
            executable_size: "2048".into(),
            executable_modified: "1700000000:6".into(),
            executable_sha256: "b".repeat(64),
            runtime_executable_path: PathBuf::from("/opt/dure/bin/hmux-runtime"),
            runtime_executable_device: "41".into(),
            runtime_executable_inode: "9".into(),
            runtime_executable_size: "4096".into(),
            runtime_executable_modified: "1700000000:7".into(),
            runtime_executable_sha256: "c".repeat(64),
            discovery_root: PathBuf::from("/home/dure/.dure/state/hmux-hosts"),
            discovery_device: "42".into(),
            discovery_inode: "10".into(),
        }
    }

    fn descriptor(
        control_plane: LocalExecutableIdentity,
        hmux: HmuxToolchainIdentity,
    ) -> ServiceDescriptor {
        ServiceDescriptor {
            schema_version: SERVICE_DESCRIPTOR_SCHEMA_VERSION,
            backend_id: BACKEND_ID.into(),
            build_id: Some(control_plane_build_id().into()),
            generation: "local-v1-00000000000000000000000000000000".into(),
            activation_source_generation: None,
            socket_path: PathBuf::from("/tmp/d.1/b.0/cp.sock"),
            database_path: PathBuf::from("/home/dure/.dure/backend/application-state.sqlite3"),
            control_plane_identity: Some(control_plane),
            hmux_executable_path: Some(hmux.executable_path),
            hmux_executable_device: Some(hmux.executable_device),
            hmux_executable_inode: Some(hmux.executable_inode),
            hmux_executable_size: Some(hmux.executable_size),
            hmux_executable_modified: Some(hmux.executable_modified),
            hmux_executable_sha256: Some(hmux.executable_sha256),
            hmux_runtime_executable_path: Some(hmux.runtime_executable_path),
            hmux_runtime_executable_device: Some(hmux.runtime_executable_device),
            hmux_runtime_executable_inode: Some(hmux.runtime_executable_inode),
            hmux_runtime_executable_size: Some(hmux.runtime_executable_size),
            hmux_runtime_executable_modified: Some(hmux.runtime_executable_modified),
            hmux_runtime_executable_sha256: Some(hmux.runtime_executable_sha256),
            hmux_discovery_root: Some(hmux.discovery_root),
            hmux_discovery_device: Some(hmux.discovery_device),
            hmux_discovery_inode: Some(hmux.discovery_inode),
            process_id: 1,
            observed_at_ms: 1,
        }
    }

    #[test]
    fn remounted_device_numbers_keep_the_recorded_installation() {
        let recorded = descriptor(control_plane(), hmux());
        let control_plane = LocalExecutableIdentity {
            executable_device: "65".into(),
            ..control_plane()
        };
        let hmux = HmuxToolchainIdentity {
            executable_device: "65".into(),
            runtime_executable_device: "66".into(),
            discovery_device: "67".into(),
            ..hmux()
        };

        assert!(descriptor_records_installation(
            &recorded,
            &control_plane,
            &hmux
        ));
    }

    #[test]
    fn every_other_recorded_field_names_another_installation() {
        let recorded = descriptor(control_plane(), hmux());
        let control_planes = [
            LocalExecutableIdentity {
                executable_path: PathBuf::from("/opt/other/dure-control-plane"),
                ..control_plane()
            },
            LocalExecutableIdentity {
                executable_inode: "70".into(),
                ..control_plane()
            },
            LocalExecutableIdentity {
                executable_size: "1025".into(),
                ..control_plane()
            },
            LocalExecutableIdentity {
                executable_modified: "1700000001:5".into(),
                ..control_plane()
            },
            LocalExecutableIdentity {
                executable_sha256: "d".repeat(64),
                ..control_plane()
            },
        ];
        for control_plane in control_planes {
            assert!(!descriptor_records_installation(
                &recorded,
                &control_plane,
                &hmux()
            ));
        }
        let toolchains = [
            HmuxToolchainIdentity {
                executable_path: PathBuf::from("/opt/other/hmux"),
                ..hmux()
            },
            HmuxToolchainIdentity {
                executable_inode: "80".into(),
                ..hmux()
            },
            HmuxToolchainIdentity {
                executable_sha256: "e".repeat(64),
                ..hmux()
            },
            HmuxToolchainIdentity {
                runtime_executable_inode: "90".into(),
                ..hmux()
            },
            HmuxToolchainIdentity {
                runtime_executable_modified: "1700000001:7".into(),
                ..hmux()
            },
            HmuxToolchainIdentity {
                discovery_root: PathBuf::from("/home/dure/other-hosts"),
                ..hmux()
            },
            HmuxToolchainIdentity {
                discovery_inode: "100".into(),
                ..hmux()
            },
        ];
        for hmux in toolchains {
            assert!(!descriptor_records_installation(
                &recorded,
                &control_plane(),
                &hmux
            ));
        }
    }

    #[test]
    fn a_descriptor_without_a_complete_identity_records_no_installation() {
        let mut recorded = descriptor(control_plane(), hmux());
        recorded.control_plane_identity = None;
        assert!(!descriptor_records_installation(
            &recorded,
            &control_plane(),
            &hmux()
        ));

        let mut recorded = descriptor(control_plane(), hmux());
        recorded.hmux_runtime_executable_sha256 = None;
        assert!(!descriptor_records_installation(
            &recorded,
            &control_plane(),
            &hmux()
        ));
    }
}
