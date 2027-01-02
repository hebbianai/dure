//! The kernel identity of a backend on a local connection. A desktop
//! submission and a backend handover check the same connected peer.

#[cfg(target_os = "linux")]
use hmux_client::LocalFileIdentity;
use hmux_client::ProcessDescriptor;
use std::path::Path;

use crate::local_stream::LocalStream;

/// A process generation. Handover requires a pidfd on Linux, while a
/// desktop request can use the peer pid and observed start on older kernels.
/// On macOS both require the audit token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Exact(Kernel);

#[cfg(target_os = "linux")]
type Kernel = ProcessDescriptor;
#[cfg(target_os = "macos")]
type Kernel = [u32; 8];
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
type Kernel = std::convert::Infallible;

impl Exact {
    pub fn process_id(&self) -> u32 {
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

    /// A different generation of this pid, for handover tests.
    #[cfg(all(
        feature = "test-support",
        any(target_os = "linux", target_os = "macos")
    ))]
    pub fn another_generation(&self) -> Self {
        let mut other = self.clone();
        #[cfg(target_os = "linux")]
        other.0.start_marker.push_str("-another-start");
        #[cfg(target_os = "macos")]
        {
            other.0[7] = other.0[7].wrapping_add(1);
        }
        other
    }
}

/// A kernel that gives no pidfd of a socket's peer, before Linux 6.5.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct NoPidfd;

/// The process at the other end of `stream`, read through a pidfd of it:
/// none once it has ended, whichever process has its pid now.
#[cfg(target_os = "linux")]
fn pidfd_peer(stream: &LocalStream) -> Result<Option<ProcessDescriptor>, NoPidfd> {
    use hmux_local_platform::local_peer_identity::{
        PeerIdentityError, pidfd_process_id, socket_peer_pidfd,
    };
    use std::os::fd::AsFd as _;
    let pidfd = match socket_peer_pidfd(stream.as_fd()) {
        Ok(pidfd) => pidfd,
        Err(PeerIdentityError::Os { source, .. })
            if source.raw_os_error() == Some(libc::ENOPROTOOPT) =>
        {
            return Err(NoPidfd);
        }
        Err(_) => return Ok(None),
    };
    let Some(pid) = pidfd_process_id(pidfd.as_fd()) else {
        return Ok(None);
    };
    let process = hmux_client::exact_local_process_generation(pid).ok();
    // Still running once its start was read, so that start is its own.
    Ok(process.filter(|_| pidfd_process_id(pidfd.as_fd()) == Some(pid)))
}

/// The peer of a request, shared by the app and the agent's command.
/// Only a missing kernel feature allows reading the start by pid. An
/// unreadable or exited peer on a supporting kernel stays a refusal.
pub fn request_process(stream: &LocalStream) -> Option<ProcessDescriptor> {
    #[cfg(target_os = "linux")]
    {
        request_identity(stream, pidfd_peer(stream))
    }
    #[cfg(not(target_os = "linux"))]
    peer_by_pid(stream)
}

#[cfg(target_os = "linux")]
fn request_identity(
    stream: &LocalStream,
    peer: Result<Option<ProcessDescriptor>, NoPidfd>,
) -> Option<ProcessDescriptor> {
    peer.unwrap_or_else(|NoPidfd| peer_by_pid(stream))
}

/// Not read on Windows yet, so there no program is taken for the one asked.
#[cfg(windows)]
fn peer_by_pid(_stream: &LocalStream) -> Option<ProcessDescriptor> {
    None
}

#[cfg(unix)]
fn peer_by_pid(stream: &LocalStream) -> Option<ProcessDescriptor> {
    use std::os::fd::AsFd as _;
    let pid = hmux_local_platform::local_peer_identity::socket_peer_process(stream.as_fd()).ok()?;
    hmux_client::exact_local_process_generation(pid).ok()
}

/// The program at the other end of a connection. Read once when the connection
/// is accepted and again for a request, it is equal only while the same
/// process still runs the same program.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Program {
    /// On macOS the audit token, which is another one once the process runs
    /// another program.
    process: Exact,
    #[cfg(target_os = "linux")]
    file: LocalFileIdentity,
}

impl Program {
    /// An Apps registration is accepted only from our own gateway executable.
    pub fn is_backend_program(&self) -> bool {
        #[cfg(target_os = "linux")]
        return std::env::current_exe()
            .ok()
            .and_then(|path| path.canonicalize().ok())
            .and_then(BackendProgram::installed)
            .is_some_and(|program| program.runs(&self.process));
        #[cfg(target_os = "macos")]
        {
            BackendProgram::Release.runs(&self.process)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        false
    }

    /// Whether this peer is another process running `dure-control-plane`
    /// (such as `dure-control-plane gateway` relaying an SSH client), or a
    /// separate peer whose executable cannot be inspected (fail closed).
    /// Always `false` for the current process itself.
    pub fn is_gateway_peer(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            if self.process.process_id() == std::process::id() {
                return false;
            }
            if self.is_backend_program() {
                return true;
            }
            #[cfg(target_os = "macos")]
            {
                let Some(path) = executable_path(&self.process) else {
                    return true;
                };
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_control_plane_binary_name)
                {
                    return true;
                }
                std::env::current_exe()
                    .ok()
                    .and_then(|own| own.canonicalize().ok())
                    .zip(path.canonicalize().ok())
                    .is_some_and(|(own, peer)| own == peer)
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::unix::ffi::OsStrExt as _;
                let running = format!("/proc/{}/exe", self.process.process_id());
                let Ok(link) = std::fs::read_link(&running) else {
                    return true;
                };
                let raw = link.as_os_str().as_bytes();
                let trimmed = raw.strip_suffix(b" (deleted)").unwrap_or(raw);
                let trimmed_path = Path::new(std::ffi::OsStr::from_bytes(trimmed));
                if trimmed_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_control_plane_binary_name)
                {
                    return true;
                }
                LocalFileIdentity::at(Path::new("/proc/self/exe")).ok() == Some(self.file)
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        false
    }

    /// Whether `process` is this program's own, so that what was checked of
    /// the one holds for the other.
    pub fn runs_as(&self, process: &Exact) -> bool {
        self.process == *process
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_control_plane_binary_name(name: &str) -> bool {
    name == "dure-control-plane" || name.starts_with("dure-control-plane-")
}

/// None where the system doesn't say, or the process changed meanwhile.
pub fn program(stream: &LocalStream) -> Option<Program> {
    #[cfg(target_os = "linux")]
    {
        let process = request_process(stream)?;
        let running = format!("/proc/{}/exe", process.process_id);
        let file = LocalFileIdentity::at(Path::new(&running)).ok()?;
        (request_process(stream).as_ref() == Some(&process)).then_some(Program {
            process: Exact(process),
            file,
        })
    }
    #[cfg(not(target_os = "linux"))]
    exact_peer(stream).map(|process| Program { process })
}

#[cfg(all(
    feature = "test-support",
    any(target_os = "linux", target_os = "macos")
))]
impl Program {
    /// The same connection held by another process, for tests.
    pub fn of_another_process(&self) -> Self {
        let mut other = self.clone();
        other.process = self.process.another_generation();
        other
    }
}

/// The listener at the other end of `stream` bound `path` itself: its socket
/// wasn't moved or linked there from another path.
pub fn bound_at(stream: &LocalStream, path: &Path) -> bool {
    #[cfg(unix)]
    return stream
        .peer_addr()
        .is_ok_and(|address| address.as_pathname() == Some(path));
    // A pipe has no second name.
    #[cfg(windows)]
    {
        let _ = (stream, path);
        true
    }
}

/// On a kernel that gives no pidfd of a socket's peer, none.
#[cfg(target_os = "linux")]
pub fn exact_peer(stream: &LocalStream) -> Option<Exact> {
    let process = pidfd_peer(stream);
    process.ok().flatten().map(Exact)
}

#[cfg(target_os = "macos")]
pub fn exact_peer(stream: &LocalStream) -> Option<Exact> {
    use std::os::fd::AsFd as _;
    let token = hmux_local_platform::local_peer_identity::socket_peer_audit_token;
    token(stream.as_fd()).ok().map(Exact)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn exact_peer(_stream: &LocalStream) -> Option<Exact> {
    None
}

/// A relay may serve the signed desktop alone. The same account also runs
/// agent commands and the SSH gateway, neither of which is that program.
pub fn desktop(stream: &LocalStream) -> Option<Exact> {
    #[cfg(target_os = "macos")]
    {
        let peer = exact_peer(stream)?;
        let requirement = DESKTOP_RELEASE.parse().ok()?;
        if dure_code_signature::meets(&peer.0, &requirement)
            && dure_code_signature::hardened(&peer.0)
            && exact_peer(stream).as_ref() == Some(&peer)
        {
            return Some(peer);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = stream;
    None
}

/// Whether this running `dure-control-plane` executable carries the official
/// macOS Developer ID release signature. Cached once per backend process.
#[cfg(target_os = "macos")]
pub fn self_is_release_backend() -> bool {
    static IS_RELEASE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS_RELEASE.get_or_init(|| {
        use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
        let Ok(requirement) = RELEASE.parse::<SecRequirement>() else {
            return false;
        };
        SecCode::for_self(Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    })
}

/// Returns true when `executable` matches a known desktop app location:
/// - owned by root (system install `/usr/bin/dure-desktop`, `/Applications/...`),
/// - inside a read-only directory (AppImage FUSE mount),
/// - inside a packaged app tree (`<prefix>/bin/dure-desktop` or
///   `<bundle>.app/Contents/MacOS/Dure`) that either contains `own_exe` or
///   carries the same `resources/dure-cli/current/install.json` as `own_exe`
///   (supporting extracted AppImages and user-installed bundles that bootstrap
///   `dure-control-plane` into `~/.local/share/hebbian-ide-cli`), or
/// - a local Cargo desktop build (`.../src-tauri/target/{debug,release}/{dure,dure-desktop}`
///   beside `src-tauri/Cargo.toml` naming `dure`), only when this backend is
///   itself a local build (never for an installed Dure).
///
/// Never matches a `dure` CLI binary inside `hebbian-ide-cli`.
///
/// On Linux (and unsigned local builds) there is no OS signature to ask, so
/// this check keeps shells, scripts, and an agent's commands from removing
/// conversations by mistake. It is not proof that a person pressed Remove, so
/// nothing else may rely on it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn is_trusted_desktop_binary_path(executable: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let Ok(canonical_exe) = std::fs::canonicalize(executable) else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(&canonical_exe) else {
        return false;
    };
    if !meta.is_file() || in_a_bundle_without_the_command(&canonical_exe) {
        return false;
    }
    if meta.uid() == 0 {
        return true;
    }
    if let Some(parent) = canonical_exe.parent()
        && let Ok(parent_meta) = std::fs::metadata(parent)
        && parent_meta.mode() & 0o222 == 0
    {
        return true;
    }
    let Ok(own_exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return false;
    };
    is_trusted_desktop_binary_for(&canonical_exe, &own_exe)
}

/// The app's bundle carries the `dure` command. A bundle without it is another
/// program, such as the one that starts sessions, whatever its name.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn in_a_bundle_without_the_command(canonical_exe: &Path) -> bool {
    let Some(contents) = canonical_exe
        .parent()
        .filter(|folder| folder.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
    else {
        return false;
    };
    !contents.join("Resources/resources/dure-cli").is_dir()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_trusted_desktop_binary_for(canonical_exe: &Path, own_exe: &Path) -> bool {
    if canonical_exe
        .components()
        .any(|component| component.as_os_str() == "hebbian-ide-cli")
    {
        return false;
    }
    let Some(peer_dir) = canonical_exe.parent() else {
        return false;
    };
    let Some(own_dir) = own_exe.parent() else {
        return false;
    };
    let own_install_manifest = own_dir
        .parent()
        .map(|version_root| version_root.join("install.json"))
        .and_then(|path| read_bounded_manifest(&path));

    let matches_packaged_manifest = |bundle_cli_root: &Path| {
        let Some(ref own_manifest) = own_install_manifest else {
            return false;
        };
        let bundled_manifest = bundle_cli_root.join("current/install.json");
        let bundled_backend = bundle_cli_root.join("current/bin/dure-control-plane");
        bundled_backend.is_file()
            && read_bounded_manifest(&bundled_manifest).as_ref() == Some(own_manifest)
    };

    // Linux installed package or extracted AppImage:
    // `<prefix>/bin/dure-desktop` paired with `<prefix>/lib/Dure/resources/dure-cli`
    // (or `own_exe` directly under `<prefix>/lib/Dure`).
    if peer_dir.file_name().and_then(|n| n.to_str()) == Some("bin")
        && let Some(prefix) = peer_dir.parent()
    {
        let lib_dure = prefix.join("lib/Dure");
        if own_dir.starts_with(&lib_dure)
            || matches_packaged_manifest(&lib_dure.join("resources/dure-cli"))
        {
            return true;
        }
    }

    // macOS `.app` bundle:
    // `<bundle>.app/Contents/MacOS/Dure` paired with
    // `<bundle>.app/Contents/Resources/resources/dure-cli`.
    if peer_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS")
        && let Some(contents) = peer_dir.parent()
        && contents.file_name().and_then(|n| n.to_str()) == Some("Contents")
        && contents.join("Info.plist").is_file()
    {
        let resources = contents.join("Resources");
        if own_dir.starts_with(&resources)
            || own_dir == peer_dir
            || matches_packaged_manifest(&resources.join("resources/dure-cli"))
        {
            return true;
        }
    }

    // Local Cargo dev/QA build:
    // `<repo>/src-tauri/target/{debug,release}/{dure,dure-desktop}` beside
    // `<repo>/src-tauri/Cargo.toml` naming `dure`, only when this backend is
    // itself a local build (same checkout target directory or a `dev-*`/`qa-*`
    // channel installation — never an installed stable Dure).
    if matches!(
        peer_dir.file_name().and_then(|n| n.to_str()),
        Some("debug" | "release")
    ) && let Some(target_dir) = peer_dir.parent()
        && target_dir.file_name().and_then(|n| n.to_str()) == Some("target")
        && let Some(src_tauri) = target_dir.parent()
        && src_tauri.file_name().and_then(|n| n.to_str()) == Some("src-tauri")
        && let Some(repo_root) = src_tauri.parent()
        && is_local_build_backend(own_exe, own_dir, repo_root)
        && let Some(manifest) = read_bounded_manifest(&src_tauri.join("Cargo.toml"))
        && std::str::from_utf8(&manifest).is_ok_and(|text| text.contains("name = \"dure\""))
    {
        return true;
    }

    false
}

/// Whether `own_exe` is a local development/QA backend rather than an installed
/// Dure backend: either built inside `repo_root`'s own Cargo `target/{debug,release}`
/// directory, or installed under a `dev-*` / `qa-*` channel directory.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_local_build_backend(own_exe: &Path, own_dir: &Path, repo_root: &Path) -> bool {
    if own_exe.starts_with(repo_root)
        && matches!(
            own_dir.file_name().and_then(|n| n.to_str()),
            Some("debug" | "release")
        )
        && own_dir
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|n| n.to_str())
            == Some("target")
    {
        return true;
    }
    let components: Vec<&str> = own_exe
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    components.windows(3).any(|window| {
        window[0] == "hebbian-ide-cli"
            && window[1] == "channels"
            && (window[2].starts_with("dev-") || window[2].starts_with("qa-"))
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn read_bounded_manifest(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_MANIFEST_BYTES).then_some(bytes)
}

/// Executable path of a macOS audit-token peer (`proc_pidpath_audittoken`).
#[cfg(target_os = "macos")]
pub fn executable_path(peer: &Exact) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    unsafe extern "C" {
        fn proc_pidpath_audittoken(
            token: *const [u32; 8],
            buffer: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let mut buffer = [0u8; 4096];
    // SAFETY: `peer.0` is an 8-word macOS audit token and `buffer` is writable
    // for its full length.
    let length = unsafe {
        proc_pidpath_audittoken(&peer.0, buffer.as_mut_ptr().cast(), buffer.len() as u32)
    };
    let length = usize::try_from(length).ok()?;
    (length > 0 && length <= buffer.len())
        .then(|| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..length])))
}

/// Checks that a Linux peer process runs a `dure-desktop` binary whose
/// on-disk file identity still matches `/proc/<pid>/exe` (refusing deleted
/// binaries) and satisfies [`is_trusted_desktop_binary_path`].
///
/// On Linux there is no OS signature to ask, so this check keeps shells,
/// scripts, and an agent's commands from removing conversations by mistake.
/// It is not proof that a person pressed Remove, so nothing else may rely on it.
#[cfg(target_os = "linux")]
pub fn is_installed_linux_desktop(process: &ProcessDescriptor) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let running = format!("/proc/{}/exe", process.process_id);
    let Ok(link) = std::fs::read_link(&running) else {
        return false;
    };
    if link.as_os_str().as_bytes().ends_with(b" (deleted)") {
        return false;
    }
    if link.file_name().and_then(|name| name.to_str()) != Some("dure-desktop") {
        return false;
    }
    let Ok(running_id) = LocalFileIdentity::at(Path::new(&running)) else {
        return false;
    };
    let Ok(link_id) = LocalFileIdentity::at(&link) else {
        return false;
    };
    running_id == link_id && is_trusted_desktop_binary_path(&link)
}

/// The backend program expected at the other end of a local connection.
#[cfg(target_os = "linux")]
pub struct BackendProgram {
    path: std::path::PathBuf,
    file: LocalFileIdentity,
}

#[cfg(target_os = "linux")]
impl BackendProgram {
    /// The app's channel-pinned control-plane companion.
    pub fn installed(path: std::path::PathBuf) -> Option<Self> {
        let file = LocalFileIdentity::at(&path).ok()?;
        Some(Self::recorded(path, file))
    }

    /// The installation identity recorded when a backend started.
    pub fn recorded(path: std::path::PathBuf, file: LocalFileIdentity) -> Self {
        Self { path, file }
    }

    fn runs(&self, process: &Exact) -> bool {
        use std::os::unix::ffi::OsStrExt as _;
        let running = format!("/proc/{}/exe", process.process_id());
        let Ok(link) = std::fs::read_link(&running) else {
            return false;
        };
        link == self.path
            && !link.as_os_str().as_bytes().ends_with(b" (deleted)")
            && LocalFileIdentity::at(Path::new(&running)).ok() == Some(self.file)
            && LocalFileIdentity::at(&link).ok() == Some(self.file)
    }
}

#[cfg(target_os = "macos")]
pub const RELEASE: &str = dure_code_signature::released!("dure-control-plane");

#[cfg(target_os = "macos")]
const DESKTOP_RELEASE: &str = dure_code_signature::released_app!();

#[cfg(target_os = "macos")]
pub enum BackendProgram {
    Release,
    #[cfg(any(test, feature = "test-support"))]
    ThisBuild,
}

#[cfg(target_os = "macos")]
impl BackendProgram {
    fn runs(&self, process: &Exact) -> bool {
        let requirement = match self {
            Self::Release => RELEASE.parse().ok(),
            #[cfg(any(test, feature = "test-support"))]
            Self::ThisBuild => this_build(),
        };
        requirement.is_some_and(|requirement| dure_code_signature::meets(&process.0, &requirement))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub enum BackendProgram {}

impl BackendProgram {
    #[cfg(any(test, feature = "test-support"))]
    pub fn this_build() -> Option<Self> {
        #[cfg(target_os = "linux")]
        return Self::installed(std::env::current_exe().ok()?.canonicalize().ok()?);
        #[cfg(target_os = "macos")]
        return Some(Self::ThisBuild);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        None
    }

    /// Handover always needs the kernel's exact identity.
    pub fn prove(&self, stream: &LocalStream, socket: &Path) -> Option<Exact> {
        self.check(stream, socket, exact_peer)
    }

    pub fn prove_request(&self, stream: &LocalStream, socket: &Path) -> Option<Exact> {
        #[cfg(target_os = "linux")]
        let peer = |stream: &LocalStream| request_process(stream).map(Exact);
        #[cfg(not(target_os = "linux"))]
        let peer = exact_peer;
        self.check(stream, socket, peer)
    }

    /// Check the same generation on both sides of the program check.
    fn check(
        &self,
        stream: &LocalStream,
        socket: &Path,
        peer: fn(&LocalStream) -> Option<Exact>,
    ) -> Option<Exact> {
        if !bound_at(stream, socket) {
            return None;
        }
        let process = peer(stream)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !self.runs(&process) {
            return None;
        }
        (peer(stream).as_ref() == Some(&process)).then_some(process)
    }
}

/// This build's own designated requirement.
#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
fn this_build() -> Option<security_framework::os::macos::code_signing::SecRequirement> {
    use core_foundation::base::TCFType as _;
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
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

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
async fn only_an_unsupported_pidfd_allows_the_request_to_use_pid_and_start() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("backend.sock");
    let _listener = tokio::net::UnixListener::bind(&path).unwrap();
    let stream = LocalStream::connect(&path).await.unwrap();
    let program = BackendProgram::this_build().unwrap();
    let older_kernel = |stream: &LocalStream| request_identity(stream, Err(NoPidfd)).map(Exact);
    let process = program.check(&stream, &path, older_kernel).unwrap();
    assert_eq!(process.process_id(), std::process::id());
    assert_eq!(request_identity(&stream, Ok(None)), None);
    let other = BackendProgram::installed(root.path().to_path_buf()).unwrap();
    assert!(other.check(&stream, &path, older_kernel).is_none());
    assert_eq!(
        program.prove(&stream, &path).is_some(),
        crate::test_support::exact_peers()
    );
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn trusted_desktop_binary_path_matches_installed_bundles_and_restricts_local_builds() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("dure-desktop");
    std::fs::write(&outside, b"fake").unwrap();
    assert!(
        !is_trusted_desktop_binary_path(&outside),
        "a binary outside any desktop install must be rejected"
    );

    // Read-only mount directory (such as an AppImage FUSE mount) is accepted.
    let readonly_dir = tmp.path().join("ro");
    std::fs::create_dir(&readonly_dir).unwrap();
    let readonly_bin = readonly_dir.join("dure-desktop");
    std::fs::write(&readonly_bin, b"fake").unwrap();
    std::fs::set_permissions(&readonly_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let accepted = is_trusted_desktop_binary_path(&readonly_bin);
    // Restore write permission so tempfile cleanup succeeds.
    std::fs::set_permissions(&readonly_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(accepted, "a read-only mount directory is accepted");

    // Installed CLI backend in ~/.local/share/hebbian-ide-cli/versions/v1/bin/dure-control-plane.
    let cli_version = tmp
        .path()
        .join("home/.local/share/hebbian-ide-cli/versions/v1");
    std::fs::create_dir_all(cli_version.join("bin")).unwrap();
    let own_backend = cli_version.join("bin/dure-control-plane");
    std::fs::write(&own_backend, b"backend").unwrap();
    let manifest = br#"{"schemaVersion":3,"buildId":"0.3.96+abc"}"#;
    std::fs::write(cli_version.join("install.json"), manifest).unwrap();

    // A CLI binary named `dure` sitting right beside `dure-control-plane` in hebbian-ide-cli is rejected.
    let cli_dure = cli_version.join("bin/dure");
    std::fs::write(&cli_dure, b"cli").unwrap();
    assert!(
        !is_trusted_desktop_binary_for(&cli_dure, &own_backend),
        "hebbian-ide-cli/bin/dure must never be trusted as the desktop app"
    );

    // Extracted Linux AppImage / installed tree carrying matching install.json is accepted.
    let linux_prefix = tmp.path().join("appdir/usr");
    let linux_bin = linux_prefix.join("bin/dure-desktop");
    let linux_cli = linux_prefix.join("lib/Dure/resources/dure-cli/current");
    std::fs::create_dir_all(linux_bin.parent().unwrap()).unwrap();
    std::fs::create_dir_all(linux_cli.join("bin")).unwrap();
    std::fs::write(&linux_bin, b"desktop").unwrap();
    std::fs::write(linux_cli.join("bin/dure-control-plane"), b"backend").unwrap();
    std::fs::write(linux_cli.join("install.json"), manifest).unwrap();
    assert!(
        is_trusted_desktop_binary_for(&linux_bin, &own_backend),
        "extracted Linux package with matching bundled install.json must be accepted"
    );
    std::fs::write(linux_cli.join("install.json"), b"{\"buildId\":\"other\"}").unwrap();
    assert!(
        !is_trusted_desktop_binary_for(&linux_bin, &own_backend),
        "Linux package with mismatched install.json must be rejected"
    );

    // macOS .app bundle carrying matching install.json is accepted.
    let app_contents = tmp.path().join("Dure.app/Contents");
    let app_bin = app_contents.join("MacOS/Dure");
    let app_cli = app_contents.join("Resources/resources/dure-cli/current");
    std::fs::create_dir_all(app_bin.parent().unwrap()).unwrap();
    std::fs::create_dir_all(app_cli.join("bin")).unwrap();
    std::fs::write(app_contents.join("Info.plist"), b"<plist/>").unwrap();
    std::fs::write(&app_bin, b"desktop").unwrap();
    std::fs::write(app_cli.join("bin/dure-control-plane"), b"backend").unwrap();
    std::fs::write(app_cli.join("install.json"), manifest).unwrap();
    assert!(
        is_trusted_desktop_binary_for(&app_bin, &own_backend),
        "macOS .app bundle with matching bundled install.json must be accepted"
    );

    // Local Cargo desktop build under src-tauri/target/debug/dure:
    // refused by an installed backend, accepted only when the backend itself is
    // a local build (same checkout target directory or a dev-/qa- channel).
    let dev_repo = tmp.path().join("repo/src-tauri");
    let dev_bin = dev_repo.join("target/debug/dure");
    std::fs::create_dir_all(dev_bin.parent().unwrap()).unwrap();
    std::fs::write(dev_repo.join("Cargo.toml"), b"[package]\nname = \"dure\"\n").unwrap();
    std::fs::write(&dev_bin, b"dev-desktop").unwrap();
    assert!(
        !is_trusted_desktop_binary_for(&dev_bin, &own_backend),
        "an installed backend must refuse a local Cargo build folder"
    );

    let local_cargo_backend = tmp
        .path()
        .join("repo/crates/dure-app/target/debug/dure-control-plane");
    std::fs::create_dir_all(local_cargo_backend.parent().unwrap()).unwrap();
    std::fs::write(&local_cargo_backend, b"local-backend").unwrap();
    assert!(
        is_trusted_desktop_binary_for(&dev_bin, &local_cargo_backend),
        "a backend built in the same checkout target directory accepts its local desktop build"
    );

    let qa_backend = tmp.path().join(
        "home/.local/share/hebbian-ide-cli/channels/qa-4898/versions/v1/bin/dure-control-plane",
    );
    std::fs::create_dir_all(qa_backend.parent().unwrap()).unwrap();
    std::fs::write(&qa_backend, b"qa-backend").unwrap();
    assert!(
        is_trusted_desktop_binary_for(&dev_bin, &qa_backend),
        "a dev/qa channel backend accepts a local Cargo desktop build"
    );

    let stable_channel_backend = tmp.path().join(
        "home/.local/share/hebbian-ide-cli/channels/stable/versions/v1/bin/dure-control-plane",
    );
    std::fs::create_dir_all(stable_channel_backend.parent().unwrap()).unwrap();
    std::fs::write(&stable_channel_backend, b"stable-backend").unwrap();
    assert!(
        !is_trusted_desktop_binary_for(&dev_bin, &stable_channel_backend),
        "a non-dev/qa channel backend must refuse a local Cargo build folder"
    );
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
fn another_start(process: &Exact) -> Exact {
    let mut other = process.clone();
    #[cfg(target_os = "linux")]
    other.0.start_marker.push_str("-another-start");
    #[cfg(target_os = "macos")]
    {
        other.0[7] = other.0[7].wrapping_add(1);
    }
    other
}

/// The connection's program is the one that ran when it was accepted.
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn a_connections_program_stays_equal_only_for_the_same_process_and_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("backend.sock");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let _app = LocalStream::connect(&path).await.unwrap();
    let (backend, _) = listener.accept().await.unwrap();
    let opened = program(&backend).unwrap();
    assert_eq!(program(&backend).as_ref(), Some(&opened));
    assert_eq!(opened.process.process_id(), std::process::id());
    assert!(!opened.is_gateway_peer());
    assert!(is_control_plane_binary_name("dure-control-plane"));
    assert!(is_control_plane_binary_name("dure-control-plane-v139"));
    assert!(!is_control_plane_binary_name("node"));
    assert!(!is_control_plane_binary_name("Dure"));
    if let Some(process) = exact_peer(&backend) {
        assert!(opened.runs_as(&process));
    }
    assert!(!opened.runs_as(&another_start(&opened.process)));
    #[cfg(target_os = "linux")]
    {
        let another_file = tempfile::NamedTempFile::new().unwrap();
        let replaced = Program {
            file: LocalFileIdentity::at(another_file.path()).unwrap(),
            ..opened.clone()
        };
        assert_ne!(replaced, opened);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn a_bundle_without_the_command_is_not_the_app_even_where_only_root_writes() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = tempfile::tempdir().unwrap();
    let contents = tmp.path().join("Dure.app/Contents");
    let folder = contents.join("MacOS");
    std::fs::create_dir_all(&folder).unwrap();
    let executable = folder.join("Dure");
    std::fs::write(&executable, b"program").unwrap();
    let trusted = || {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let trusted = is_trusted_desktop_binary_path(&executable);
        // Restore write permission so tempfile cleanup succeeds.
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        trusted
    };
    assert!(!trusted());
    std::fs::create_dir_all(contents.join("Resources/resources/dure-cli")).unwrap();
    assert!(trusted());
}
