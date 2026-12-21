//! What crosses from a backend to the one that replaces it (#2843): the Hmux
//! Host each of its agents runs in, in its answer to `backend.shutdown`, so
//! an agent's command still has its session's root after an update. The
//! new backend takes them only from the process it proved, while it was
//! staged, to be a Dure backend serving the generation it replaces: then
//! every client still reaches that one at its socket. From any other
//! process, and on a platform where that can't be proven, it takes none.

use std::io;
use std::path::Path;
use std::time::Duration;

use hmux_client::ProcessDescriptor;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::ServiceDescriptor;
use crate::phone_hub::personal_secret::{Peer, peer_of};
use crate::workflow_launch::started_hosts::Carried;

/// How long the backend being replaced has to take the connection.
const PROOF_TIMEOUT: Duration = Duration::from_secs(2);

/// The process serving `current`, the backend a staged one replaces, at
/// `socket`, the path its generation is served at: the one the kernel
/// names, with the pid `current` records, when it is a Dure backend. None
/// for any other process.
pub(crate) async fn prove(socket: &Path, current: &ServiceDescriptor) -> Option<ProcessDescriptor> {
    let stream = tokio::time::timeout(PROOF_TIMEOUT, UnixStream::connect(socket))
        .await
        .ok()?
        .ok()?;
    let Peer(process) = peer_of(&stream)?;
    if process.process_id != current.process_id || !runs_dure_backend(&stream, &process, current) {
        return None;
    }
    // That same process still, not a later one that has its pid.
    answers(&stream, &process).then_some(process)
}

/// Sends `line` at `socket` and reads the answer, up to `most` bytes, and
/// whether `proven` answered it: the kernel names that exact process at the
/// other end before the request goes, and no other one has its pid once the
/// answer is read. It may be gone by then: it stops once it has answered.
pub(crate) async fn exchange(
    socket: &Path,
    line: &str,
    proven: Option<&ProcessDescriptor>,
    most: u64,
) -> io::Result<(Vec<u8>, bool)> {
    let mut stream = UnixStream::connect(socket).await?;
    let proven = proven.filter(|process| answers(&stream, process));
    stream.write_all(line.as_bytes()).await?;
    let mut answer = Vec::new();
    (&mut stream).take(most).read_to_end(&mut answer).await?;
    let proven =
        proven.is_some_and(|process| peer_of(&stream).is_none_or(|Peer(now)| now == *process));
    Ok((answer, proven))
}

/// The Hosts a stopping backend's answer carries: none in an older one's
/// answer, which has no such field, nor in one that isn't valid. An entry
/// that can't be read is left out alone.
pub(crate) fn hosts_in(answer: &[u8]) -> Vec<Carried> {
    let Ok(mut answer) = serde_json::from_slice::<Value>(answer) else {
        return Vec::new();
    };
    if answer["kind"] != crate::BACKEND_RESPONSE_KIND {
        return Vec::new();
    }
    let Value::Array(entries) = answer["result"]["startedHosts"].take() else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect()
}

/// Whether `process`, that exact one, is at the other end of `stream`.
fn answers(stream: &UnixStream, process: &ProcessDescriptor) -> bool {
    peer_of(stream).is_some_and(|Peer(peer)| peer == *process)
}

/// The process runs the backend binary `current` records as installed for
/// its generation, and that binary is still the one on disk. The kernel
/// names one removed since it started "<path> (deleted)".
#[cfg(target_os = "linux")]
fn runs_dure_backend(
    _stream: &UnixStream,
    process: &ProcessDescriptor,
    current: &ServiceDescriptor,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Some(installed) = current.control_plane_identity.as_ref() else {
        return false;
    };
    let running = format!("/proc/{}/exe", process.process_id);
    let Ok(link) = std::fs::read_link(&running) else {
        return false;
    };
    if link != installed.executable_path || link.to_string_lossy().ends_with(" (deleted)") {
        return false;
    }
    let installed_file = |path: &Path| {
        std::fs::metadata(path).is_ok_and(|file| {
            file.dev().to_string() == installed.executable_device
                && file.ino().to_string() == installed.executable_inode
        })
    };
    installed_file(Path::new(&running)) && installed_file(&installed.executable_path)
}

/// The process the connection's audit token names, that one only, is
/// signed as a Dure release of this backend.
#[cfg(target_os = "macos")]
fn runs_dure_backend(
    stream: &UnixStream,
    process: &ProcessDescriptor,
    _current: &ServiceDescriptor,
) -> bool {
    use std::os::fd::AsFd as _;
    let token = hmux_local_platform::local_peer_identity::socket_peer_audit_token;
    let Ok(token) = token(stream.as_fd()) else {
        return false;
    };
    // The token's sixth word is the pid it names (`audit_token_to_pid`).
    token[5] == process.process_id
        && signature::dure().is_some_and(|requirement| signature::meets(&token, &requirement))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn runs_dure_backend(
    _stream: &UnixStream,
    _process: &ProcessDescriptor,
    _current: &ServiceDescriptor,
) -> bool {
    false
}

#[cfg(target_os = "macos")]
mod signature {
    use core_foundation::base::TCFType as _;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };

    /// What the backend being replaced must be signed as: a Dure release.
    /// A test serves itself, so it asks for its own signature.
    pub(super) fn dure() -> Option<SecRequirement> {
        #[cfg(not(test))]
        {
            crate::release_signature::RELEASE.parse().ok()
        }
        #[cfg(test)]
        {
            this_build()
        }
    }

    /// Whether the process `token` names, and no later one with its pid,
    /// is signed as `requirement` asks.
    pub(super) fn meets(token: &[u32; 8], requirement: &SecRequirement) -> bool {
        let bytes: Vec<u8> = token.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let token = CFData::from_buffer(&bytes);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token.as_concrete_TypeRef());
        SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, requirement))
            .is_ok()
    }

    /// This build's own designated requirement.
    #[cfg(test)]
    pub(super) fn this_build() -> Option<SecRequirement> {
        use std::ffi::c_void;
        unsafe extern "C" {
            fn SecCodeCopyDesignatedRequirement(
                code: *const c_void,
                flags: u32,
                requirement: *mut *const c_void,
            ) -> i32;
        }
        let code = SecCode::for_self(Flags::NONE).ok()?;
        let mut requirement = std::ptr::null();
        // SAFETY: code is a live SecCode, and requirement is writable storage
        // for the one reference the call creates.
        let status =
            unsafe { SecCodeCopyDesignatedRequirement(code.as_CFTypeRef(), 0, &mut requirement) };
        (status == 0 && !requirement.is_null()).then(|| {
            // SAFETY: the call created this reference, and nothing else owns it.
            unsafe { SecRequirement::wrap_under_create_rule(requirement.cast_mut().cast()) }
        })
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use serde_json::json;
    use tokio::net::UnixListener;

    /// The descriptor of a backend this test process serves at `socket`,
    /// running the binary it runs.
    pub(crate) fn served_here(root: &Path, socket: &Path) -> ServiceDescriptor {
        use std::os::unix::fs::MetadataExt as _;
        let executable = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let file = std::fs::metadata(&executable).unwrap();
        serde_json::from_value(json!({
            "schemaVersion": crate::SERVICE_DESCRIPTOR_SCHEMA_VERSION,
            "backendId": crate::BACKEND_ID,
            "generation": "local-v1-00000000000000000000000000000001",
            "socketPath": socket,
            "databasePath": root.join("application-state.sqlite3"),
            "controlPlaneIdentity": {
                "executablePath": executable,
                "executableDevice": file.dev().to_string(),
                "executableInode": file.ino().to_string(),
                "executableSize": file.size().to_string(),
                "executableModified": "0:0",
                "executableSha256": "a".repeat(64)
            },
            "processId": std::process::id(),
            "observedAtMs": 1
        }))
        .unwrap()
    }

    /// A stand-in for the backend being replaced: this process, answering
    /// each request at `socket` with `result`.
    pub(crate) fn answering(socket: &Path, result: Value) -> tokio::task::JoinHandle<()> {
        let listener = UnixListener::bind(socket).unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut line = [0_u8; 1024];
                let _ = stream.read(&mut line).await;
                let answer = json!({ "kind": crate::BACKEND_RESPONSE_KIND, "result": result });
                let _ = stream.write_all(answer.to_string().as_bytes()).await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{answering, served_here};
    use super::*;
    use crate::workflow_launch::started_hosts::{Generation, StartedHosts};
    use serde_json::json;

    fn this_process() -> ProcessDescriptor {
        hmux_client::exact_local_process_generation(std::process::id()).unwrap()
    }

    fn generation() -> Generation {
        Generation::new("workspace", "session", "host-1", "terminal-1")
    }

    /// The Hosts a backend gave its agents, as its answer carries them.
    fn given_to_lead(host: &ProcessDescriptor) -> Value {
        let hosts = StartedHosts::default();
        hosts.started(generation(), host.clone());
        hosts.give("lead", &generation());
        json!({ "schemaVersion": 1, "status": "stopping", "startedHosts": hosts.to_carry() })
    }

    #[tokio::test]
    async fn the_backend_proven_at_staging_hands_over_the_hosts_its_agents_had() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, given_to_lead(&this_process()));

        let proven = prove(&socket, &served_here(root.path(), &socket)).await;
        assert_eq!(proven, Some(this_process()));
        let (answer, from_proven) = exchange(&socket, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        assert!(from_proven);
        let next = StartedHosts::default();
        assert_eq!(next.take_carried(hosts_in(&answer)), 1);
        assert_eq!(next.of("lead", &generation()), Some(this_process()));
        served.abort();
    }

    #[tokio::test]
    async fn an_older_backend_answering_without_the_field_hands_over_nothing() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, json!({ "schemaVersion": 1, "status": "stopping" }));

        let proven = prove(&socket, &served_here(root.path(), &socket)).await;
        let (answer, from_proven) = exchange(&socket, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        assert!(from_proven);
        assert_eq!(hosts_in(&answer), Vec::new());
        assert_eq!(hosts_in(b"{\"kind\": \"dure.backend.error\"}"), Vec::new());
        assert_eq!(hosts_in(b"not json"), Vec::new());

        // An entry that can't be read is left out, and the others stay.
        let good = given_to_lead(&this_process())["startedHosts"][0].clone();
        let mut unreadable = good.clone();
        unreadable["laterField"] = json!(1);
        let answer = json!({
            "kind": crate::BACKEND_RESPONSE_KIND,
            "result": { "startedHosts": [unreadable, good.clone()] },
        });
        let read = hosts_in(answer.to_string().as_bytes());
        assert_eq!(read, vec![serde_json::from_value::<Carried>(good).unwrap()]);
        served.abort();
    }

    /// A process that isn't the one the descriptor names, or runs another
    /// binary, is no proof; and an answer from another process than the
    /// proven one carries nothing.
    #[tokio::test]
    async fn a_peer_that_was_not_proven_hands_over_nothing() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, given_to_lead(&this_process()));
        let here = served_here(root.path(), &socket);

        let mut another_process = here.clone();
        another_process.process_id += 1;
        assert_eq!(prove(&socket, &another_process).await, None);
        #[cfg(target_os = "linux")]
        {
            let mut another_binary = here.clone();
            if let Some(installed) = another_binary.control_plane_identity.as_mut() {
                installed.executable_path = "/bin/sh".into();
            }
            assert_eq!(prove(&socket, &another_binary).await, None);
        }
        assert_eq!(prove(&root.path().join("nobody.sock"), &here).await, None);

        let restarted = ProcessDescriptor {
            process_id: std::process::id(),
            start_marker: format!("{}-another-start", this_process().start_marker),
        };
        let (_, from_proven) = exchange(&socket, "{}\n", Some(&restarted), 64 * 1024)
            .await
            .unwrap();
        assert!(!from_proven);
        let (_, from_nobody) = exchange(&socket, "{}\n", None, 64 * 1024).await.unwrap();
        assert!(!from_nobody);
        served.abort();
    }

    /// What one replacement took, the next one takes from it in turn.
    #[tokio::test]
    async fn two_replacements_in_a_row_carry_the_hosts_on() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.sock");
        let served = answering(&first, given_to_lead(&this_process()));
        let proven = prove(&first, &served_here(root.path(), &first)).await;
        let (answer, _) = exchange(&first, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        let second_backend = StartedHosts::default();
        second_backend.take_carried(hosts_in(&answer));
        served.abort();

        let second = root.path().join("second.sock");
        let served = answering(
            &second,
            json!({ "status": "stopping", "startedHosts": second_backend.to_carry() }),
        );
        let proven = prove(&second, &served_here(root.path(), &second)).await;
        let (answer, from_proven) = exchange(&second, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        assert!(from_proven);
        let third_backend = StartedHosts::default();
        assert_eq!(third_backend.take_carried(hosts_in(&answer)), 1);
        assert_eq!(
            third_backend.of("lead", &generation()),
            Some(this_process())
        );
        served.abort();
    }

    /// Only a Dure release's signature proves a backend: this test build
    /// has none.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_build_not_signed_as_a_dure_release_proves_nothing() {
        use std::os::fd::AsFd as _;
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, json!({}));
        let stream = UnixStream::connect(&socket).await.unwrap();
        let token =
            hmux_local_platform::local_peer_identity::socket_peer_audit_token(stream.as_fd())
                .unwrap();
        let release: security_framework::os::macos::code_signing::SecRequirement =
            crate::release_signature::RELEASE.parse().unwrap();

        assert!(signature::meets(&token, &signature::this_build().unwrap()));
        assert!(!signature::meets(&token, &release));
        served.abort();
    }
}
