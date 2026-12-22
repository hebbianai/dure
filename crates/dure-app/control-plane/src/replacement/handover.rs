//! What crosses from a backend to the one that replaces it (#2843): the Hmux
//! Host each of its agents runs in, in its answer to `backend.shutdown`, so
//! an agent's command still has its session's root after an update. The
//! new backend takes them only from the process it proved, while it was
//! staged, to be a Dure backend serving the generation it replaces: then
//! every client still reaches that one at its socket. From any other
//! process, and on a platform where that can't be proven, it takes none.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::ServiceDescriptor;
use crate::workflow_launch::started_hosts::Carried;

/// How long the backend being replaced has to take the connection, and to
/// see it closed once its answer has been read.
const PROOF_TIMEOUT: Duration = Duration::from_secs(2);

/// Exactly which process is at the other end of a socket, as the kernel holds
/// it, in a form no other process that later gets its pid can match: on Linux
/// its pid and start, read through a pidfd of it; on macOS its audit token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Exact(Kernel);

#[cfg(target_os = "linux")]
type Kernel = hmux_client::ProcessDescriptor;
#[cfg(target_os = "macos")]
type Kernel = [u32; 8];
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
type Kernel = std::convert::Infallible;

impl Exact {
    fn process_id(&self) -> u32 {
        #[cfg(target_os = "linux")]
        {
            self.0.process_id
        }
        // The token's sixth word is its pid (`audit_token_to_pid`).
        #[cfg(target_os = "macos")]
        {
            self.0[5]
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        match self.0 {}
    }
}

/// The backend a staged one proved it replaces: that exact process, serving
/// at the path its generation is served at.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Proven {
    process: Exact,
    socket: PathBuf,
}

/// The process serving `current`, the backend a staged one replaces, at
/// `socket`, the path its generation is served at: the listener the kernel
/// names there, bound at that path itself, with the pid `current` records,
/// when it is a Dure backend. `own_executable` is this backend's. None for
/// any other process.
pub(crate) async fn prove(
    socket: &Path,
    current: &ServiceDescriptor,
    own_executable: &Path,
) -> Option<Proven> {
    let backend = Backend::this_release(own_executable)?;
    let process = prove_as(socket, current, &backend).await?;
    Some(Proven {
        process,
        socket: socket.to_path_buf(),
    })
}

async fn prove_as(socket: &Path, current: &ServiceDescriptor, backend: &Backend) -> Option<Exact> {
    let stream = tokio::time::timeout(PROOF_TIMEOUT, UnixStream::connect(socket))
        .await
        .ok()?
        .ok()?;
    if !bound_at(&stream, socket) {
        return None;
    }
    let process = exact_peer(&stream)?;
    if process.process_id() != current.process_id || !backend.runs(&process, current) {
        return None;
    }
    // That same process still, now that it has been checked.
    (exact_peer(&stream).as_ref() == Some(&process)).then_some(process)
}

/// Sends `line` at `socket` and reads the answer, up to `most` bytes, and
/// whether `proven` answered it: `socket` is where it was proven, and the
/// kernel names that exact process at the other end before the request goes
/// and again once the answer is read. On
/// Linux that is the listener, whose socket no other process holds. On macOS
/// it is the process that last used the other end, so a stopping backend
/// keeps the connection until it has been read ([`wait_until_read`]), and one
/// that has closed it proves nothing.
pub(crate) async fn exchange(
    socket: &Path,
    line: &str,
    proven: Option<&Proven>,
    most: u64,
) -> io::Result<(Vec<u8>, bool)> {
    let mut stream = UnixStream::connect(socket).await?;
    let proven = proven.filter(|proven| proven.socket == socket);
    let before = proven.is_some_and(|proven| {
        bound_at(&stream, socket) && exact_peer(&stream).as_ref() == Some(&proven.process)
    });
    stream.write_all(line.as_bytes()).await?;
    let mut answer = Vec::new();
    (&mut stream).take(most).read_to_end(&mut answer).await?;
    let after = before
        && proven.is_some_and(|proven| exact_peer(&stream).as_ref() == Some(&proven.process));
    Ok((answer, after))
}

/// Once a backend has answered `backend.shutdown` with Hosts, it keeps the
/// connection until the one replacing it has read them and closed it, at
/// most a while: that one checks then that this process is still the one at
/// the other end ([`exchange`]).
pub(crate) async fn wait_until_read(client: &mut (impl AsyncRead + Unpin), answered: &Value) {
    if answered["result"]["startedHosts"]
        .as_array()
        .is_some_and(|hosts| !hosts.is_empty())
    {
        let mut byte = [0_u8; 1];
        let _ = tokio::time::timeout(PROOF_TIMEOUT, client.read(&mut byte)).await;
    }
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
    let Some(Value::Array(entries)) = answer.pointer_mut("/result/startedHosts").map(Value::take)
    else {
        return Vec::new();
    };
    entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect()
}

/// The listener at the other end of `stream` bound `path` itself: its socket
/// wasn't moved or linked there from another path.
fn bound_at(stream: &UnixStream, path: &Path) -> bool {
    stream
        .peer_addr()
        .is_ok_and(|address| address.as_pathname() == Some(path))
}

/// On a kernel that gives no pidfd of a socket's peer, none.
#[cfg(target_os = "linux")]
fn exact_peer(stream: &UnixStream) -> Option<Exact> {
    let process = crate::phone_hub::personal_secret::pidfd_peer(stream);
    process.ok().flatten().map(Exact)
}

#[cfg(target_os = "macos")]
fn exact_peer(stream: &UnixStream) -> Option<Exact> {
    use std::os::fd::AsFd as _;
    let token = hmux_local_platform::local_peer_identity::socket_peer_audit_token;
    token(stream.as_fd()).ok().map(Exact)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exact_peer(_stream: &UnixStream) -> Option<Exact> {
    None
}

/// What a Dure backend is, to this one: on Linux, a release's backend binary
/// in the folder of releases this one's own is in, at the same place in its
/// release: `<releases>/<release>/bin/dure-control-plane` for an install.
#[cfg(target_os = "linux")]
struct Backend {
    releases: std::path::PathBuf,
    within: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl Backend {
    fn this_release(own_executable: &Path) -> Option<Self> {
        let own = std::fs::canonicalize(own_executable).ok()?;
        let release = own.parent()?.parent()?;
        Some(Self {
            releases: release.parent()?.to_path_buf(),
            within: own.strip_prefix(release).ok()?.to_path_buf(),
        })
    }

    /// `path` is the backend binary of a release in that folder.
    fn is_release(&self, path: &Path) -> bool {
        path.strip_prefix(&self.releases).is_ok_and(|rest| {
            let mut parts = rest.components();
            matches!(parts.next(), Some(std::path::Component::Normal(_)))
                && parts.as_path() == self.within
        })
    }

    /// `process` runs a release's backend from that folder, the binary
    /// `current` records as installed for its generation, and that binary is
    /// still the one on disk. The kernel names one removed since it started
    /// "<path> (deleted)".
    fn runs(&self, process: &Exact, current: &ServiceDescriptor) -> bool {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::MetadataExt as _;
        let Some(installed) = current.control_plane_identity.as_ref() else {
            return false;
        };
        let running = format!("/proc/{}/exe", process.process_id());
        let Ok(link) = std::fs::read_link(&running) else {
            return false;
        };
        let release =
            self.is_release(&link) && !link.as_os_str().as_bytes().ends_with(b" (deleted)");
        let installed_file = |path: &Path| {
            std::fs::metadata(path).is_ok_and(|file| {
                file.dev().to_string() == installed.executable_device
                    && file.ino().to_string() == installed.executable_inode
            })
        };
        release
            && link == installed.executable_path
            && installed_file(Path::new(&running))
            && installed_file(&link)
    }
}

/// What a Dure backend is, to this one: on macOS, signed as a Dure release.
#[cfg(target_os = "macos")]
struct Backend(security_framework::os::macos::code_signing::SecRequirement);

#[cfg(target_os = "macos")]
impl Backend {
    /// A test serves itself, so it asks for its own signature.
    fn this_release(_own_executable: &Path) -> Option<Self> {
        #[cfg(not(test))]
        {
            crate::release_signature::RELEASE.parse().ok().map(Self)
        }
        #[cfg(test)]
        {
            signature::this_build().map(Self)
        }
    }

    /// The process the audit token names, that one only, is signed so.
    fn runs(&self, process: &Exact, _current: &ServiceDescriptor) -> bool {
        signature::meets(&process.0, &self.0)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
struct Backend;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl Backend {
    fn this_release(_own_executable: &Path) -> Option<Self> {
        None
    }

    fn runs(&self, _process: &Exact, _current: &ServiceDescriptor) -> bool {
        false
    }
}

#[cfg(target_os = "macos")]
mod signature {
    use core_foundation::base::TCFType as _;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };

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

    /// Whether this kernel names a socket's peer exactly. A Linux kernel
    /// before 6.5 gives no pidfd of it, so there a backend proves nothing.
    pub(crate) fn exact_peers() -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd as _;
            let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
            let mut pidfd: libc::c_int = -1;
            let mut length = libc::socklen_t::try_from(std::mem::size_of_val(&pidfd)).unwrap();
            // SAFETY: pidfd is writable storage of the advertised size, and
            // left is a live socket.
            let result = unsafe {
                libc::getsockopt(
                    left.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERPIDFD,
                    std::ptr::addr_of_mut!(pidfd).cast(),
                    &mut length,
                )
            };
            if result == 0 {
                // SAFETY: the kernel created this descriptor for this call.
                unsafe { libc::close(pidfd) };
            }
            result == 0
        }
        #[cfg(not(target_os = "linux"))]
        true
    }

    /// A stand-in for the backend being replaced: this process, answering
    /// each request at `socket` with `result` as a stopping backend does.
    pub(crate) fn answering(socket: &Path, result: Value) -> tokio::task::JoinHandle<()> {
        serving(UnixListener::bind(socket).unwrap(), result, true)
    }

    /// One answering from `listener`, which closes each connection at once
    /// when `waits` is false.
    pub(crate) fn serving(
        listener: UnixListener,
        result: Value,
        waits: bool,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut line = [0_u8; 1024];
                let _ = stream.read(&mut line).await;
                let answer = json!({ "kind": crate::BACKEND_RESPONSE_KIND, "result": result });
                let _ = stream.write_all(answer.to_string().as_bytes()).await;
                // Else it closes the connection here, which ends the answer.
                if waits {
                    let _ = stream.shutdown().await;
                    wait_until_read(&mut stream, &answer).await;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{answering, exact_peers, served_here, serving};
    use super::*;
    use crate::workflow_launch::started_hosts::{Generation, StartedHosts};
    use hmux_client::ProcessDescriptor;
    use serde_json::json;

    fn this_process() -> ProcessDescriptor {
        hmux_client::exact_local_process_generation(std::process::id()).unwrap()
    }

    fn own_executable() -> std::path::PathBuf {
        std::env::current_exe().unwrap()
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

    /// The same pid, used by another process.
    fn another_use_of(proven: &Proven) -> Proven {
        let mut other = proven.clone();
        #[cfg(target_os = "linux")]
        other.process.0.start_marker.push_str("-another-start");
        // The token's eighth word says which use of its pid it is.
        #[cfg(target_os = "macos")]
        {
            other.process.0[7] = other.process.0[7].wrapping_add(1);
        }
        other
    }

    /// Where the kernel names no peer exactly, nothing is proven: the tests
    /// that need a proof have nothing more to show there.
    #[tokio::test]
    async fn a_kernel_that_names_no_peer_exactly_proves_nothing() {
        if exact_peers() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, given_to_lead(&this_process()));
        let here = served_here(root.path(), &socket);
        assert_eq!(prove(&socket, &here, &own_executable()).await, None);
        served.abort();
    }

    #[tokio::test]
    async fn the_backend_proven_at_staging_hands_over_the_hosts_its_agents_had() {
        if !exact_peers() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, given_to_lead(&this_process()));

        let proven = prove(
            &socket,
            &served_here(root.path(), &socket),
            &own_executable(),
        )
        .await;
        assert_eq!(
            proven.as_ref().map(|proven| proven.process.process_id()),
            Some(std::process::id())
        );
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
        if !exact_peers() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, json!({ "schemaVersion": 1, "status": "stopping" }));

        let proven = prove(
            &socket,
            &served_here(root.path(), &socket),
            &own_executable(),
        )
        .await;
        assert!(proven.is_some());
        let (answer, from_proven) = exchange(&socket, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        // On Linux the kernel names the listener, so the answer is the proven
        // backend's. On macOS it names whoever last used the other end, and an
        // older backend, with no Hosts to wait on, closes the connection as
        // soon as it has answered: then it proves nothing, as
        // `an_answer_whose_sender_had_gone_when_it_was_read_hands_over_nothing`
        // shows (#2862). Either way it hands over nothing.
        assert_eq!(from_proven, cfg!(target_os = "linux"));
        assert_eq!(hosts_in(&answer), Vec::new());
        assert_eq!(hosts_in(b"{\"kind\": \"dure.backend.error\"}"), Vec::new());
        assert_eq!(hosts_in(b"not json"), Vec::new());
        let odd = json!({ "kind": crate::BACKEND_RESPONSE_KIND, "result": "stopping" });
        assert_eq!(hosts_in(odd.to_string().as_bytes()), Vec::new());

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

    /// A process that isn't the one the descriptor names, or isn't a Dure
    /// backend, or a socket bound at another path, is no proof; and an answer
    /// from another process than the proven one carries nothing.
    #[tokio::test]
    async fn a_peer_that_was_not_proven_hands_over_nothing() {
        if !exact_peers() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let served = answering(&socket, given_to_lead(&this_process()));
        let here = served_here(root.path(), &socket);
        let proven = prove(&socket, &here, &own_executable()).await.unwrap();

        let mut another_process = here.clone();
        another_process.process_id += 1;
        assert_eq!(
            prove(&socket, &another_process, &own_executable()).await,
            None
        );
        #[cfg(target_os = "linux")]
        {
            let installed = |change: fn(&mut crate::LocalExecutableIdentity)| {
                let mut other = here.clone();
                change(other.control_plane_identity.as_mut().unwrap());
                other
            };
            let another_binary = installed(|binary| binary.executable_path = "/bin/sh".into());
            assert_eq!(
                prove(&socket, &another_binary, &own_executable()).await,
                None
            );
            let another_file = installed(|binary| binary.executable_inode.push('0'));
            assert_eq!(prove(&socket, &another_file, &own_executable()).await, None);
            let mine = Backend::this_release(&own_executable()).unwrap();
            let another_folder = Backend {
                releases: "/opt/elsewhere".into(),
                within: mine.within.clone(),
            };
            assert_eq!(prove_as(&socket, &here, &another_folder).await, None);
        }
        #[cfg(target_os = "macos")]
        {
            let release = Backend(crate::release_signature::RELEASE.parse().unwrap());
            assert_eq!(prove_as(&socket, &here, &release).await, None);
        }
        assert_eq!(
            prove(&root.path().join("nobody.sock"), &here, &own_executable()).await,
            None
        );

        // A socket bound elsewhere and moved to the path.
        let elsewhere = root.path().join("elsewhere.sock");
        let moved = root.path().join("moved.sock");
        let listener = tokio::net::UnixListener::bind(&elsewhere).unwrap();
        std::fs::rename(&elsewhere, &moved).unwrap();
        let moved_served = serving(listener, given_to_lead(&this_process()), true);
        assert_eq!(
            prove(&moved, &served_here(root.path(), &moved), &own_executable()).await,
            None
        );
        let moved_proof = Proven {
            socket: moved.clone(),
            ..proven.clone()
        };
        let (_, from_moved) = exchange(&moved, "{}\n", Some(&moved_proof), 64 * 1024)
            .await
            .unwrap();
        assert!(!from_moved);
        moved_served.abort();

        // The same process, at another path than the one it was proven at.
        let other = root.path().join("other.sock");
        let other_served = answering(&other, given_to_lead(&this_process()));
        let (_, from_other) = exchange(&other, "{}\n", Some(&proven), 64 * 1024)
            .await
            .unwrap();
        assert!(!from_other);
        other_served.abort();

        let (_, from_another) =
            exchange(&socket, "{}\n", Some(&another_use_of(&proven)), 64 * 1024)
                .await
                .unwrap();
        assert!(!from_another);
        let (_, from_nobody) = exchange(&socket, "{}\n", None, 64 * 1024).await.unwrap();
        assert!(!from_nobody);
        served.abort();
    }

    /// A release's backend sits at the same place in every release of one
    /// folder of releases, whichever release it is.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dure_backend_is_one_of_the_releases_beside_this_ones() {
        let releases = Path::new("/home/ada/.local/share/dure/versions");
        let backend = Backend {
            releases: releases.into(),
            within: "bin/dure-control-plane".into(),
        };
        assert!(backend.is_release(&releases.join("0.3.9+b08780fbc2/bin/dure-control-plane")));
        assert!(backend.is_release(&releases.join("0.3.4+69f3ffdfbc/bin/dure-control-plane")));
        assert!(!backend.is_release(&releases.join("0.3.9+b08780fbc2/dure-control-plane")));
        assert!(!backend.is_release(&releases.join("0.3.9+b08780fbc2/x/bin/dure-control-plane")));
        assert!(!backend.is_release(&releases.join("0.3.9+b08780fbc2/bin/sh")));
        assert!(!backend.is_release(Path::new("/opt/dure/0.3.9/bin/dure-control-plane")));
        assert!(!backend.is_release(&releases.join("bin/dure-control-plane")));
    }

    /// On macOS the kernel names whoever last used the other end, so the
    /// stopping backend must still hold it once the answer is read.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn an_answer_whose_sender_had_gone_when_it_was_read_hands_over_nothing() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("old.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let served = serving(listener, given_to_lead(&this_process()), false);
        let proven = prove(
            &socket,
            &served_here(root.path(), &socket),
            &own_executable(),
        )
        .await;
        assert!(proven.is_some());

        let (answer, from_proven) = exchange(&socket, "{}\n", proven.as_ref(), 64 * 1024)
            .await
            .unwrap();
        assert_eq!(hosts_in(&answer).len(), 1);
        assert!(!from_proven);
        served.abort();
    }

    /// What one replacement took, the next one takes from it in turn.
    #[tokio::test]
    async fn two_replacements_in_a_row_carry_the_hosts_on() {
        if !exact_peers() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first.sock");
        let served = answering(&first, given_to_lead(&this_process()));
        let proven = prove(&first, &served_here(root.path(), &first), &own_executable()).await;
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
        let proven = prove(
            &second,
            &served_here(root.path(), &second),
            &own_executable(),
        )
        .await;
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

    /// A stopping backend waits for its answer to be read only when it
    /// carries Hosts, and only a while.
    #[tokio::test]
    async fn a_stopping_backend_waits_for_its_hosts_to_be_read_at_most_a_while() {
        let (mut client, _held) = tokio::io::duplex(64);
        let started = std::time::Instant::now();
        wait_until_read(&mut client, &json!({ "result": { "status": "stopping" } })).await;
        wait_until_read(&mut client, &json!({ "result": { "startedHosts": [] } })).await;
        assert!(started.elapsed() < PROOF_TIMEOUT / 2);

        let hosts = json!({ "result": { "startedHosts": [{}] } });
        let (mut client, closed) = tokio::io::duplex(64);
        drop(closed);
        wait_until_read(&mut client, &hosts).await;
        assert!(started.elapsed() < PROOF_TIMEOUT / 2);

        tokio::time::pause();
        let (mut client, _held) = tokio::io::duplex(64);
        let waiting = tokio::time::Instant::now();
        wait_until_read(&mut client, &hosts).await;
        assert!(waiting.elapsed() >= PROOF_TIMEOUT);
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
