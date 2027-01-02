//! Shared macOS client for starting a Dure process through the pre-signed
//! session starter via `launchd` (#4060).
//!
//! Both `hmux-runtime` (for session Hosts) and `dure-control-plane` (for the
//! local backend) use this client so starter verification, private plist
//! handling, `launchctl` lifecycle, and Mach order handover live in one place.

use std::env;
use std::ffi::{CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

pub use dure_code_signature::AuditToken;
use dure_code_signature::SecRequirement;
use mach2::kern_return::KERN_SUCCESS;
use mach2::task::task_info;
use mach2::task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT};
use mach2::traps::mach_task_self;

use crate::caller;
use crate::desk::{Desk, Report};
use crate::order::{LABEL_PREFIX, Order};

/// Where the desktop app unpacks verified copies of `session-starter.tar`,
/// beside `~/.local/share/hebbian-ide-cli/versions/`.
const STARTER_INSTALL_SUBPATH: &str = ".local/share/hebbian-ide-cli/session-starter";
const STARTER_CURRENT_LINK: &str = "current";
pub const STARTER_APP_NAME: &str = "Dure.app";
pub const STARTER_EXECUTABLE_REL: &str = "Contents/MacOS/Dure";

const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Upper bound on Mach-O load-command bytes read when extracting `LC_UUID`.
const MAX_MACHO_LOAD_COMMANDS_BYTES: usize = 512 * 1024;
const LC_UUID: u32 = 0x1b;
const CPU_TYPE_ARM64: u32 = 0x0100_000c;
/// Matches `desk::MAX_ORDER_BYTES` (2 MiB) so oversized orders fail before
/// creating any transient `launchd` job.
const MAX_ORDER_BYTES: usize = 2 * 1024 * 1024;
/// Darwin kernel 24.x corresponds to macOS 15 Sequoia (`LSMinimumSystemVersion`).
const MIN_DARWIN_MAJOR: u32 = 24;
/// `_CS_DARWIN_USER_TEMP_DIR` from `<unistd.h>`.
const CS_DARWIN_USER_TEMP_DIR: libc::c_int = 65537;

/// Closed set of steps where a starter launch attempt can fall back before the
/// child is committed to run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchStep {
    StarterNotInstalled,
    StarterBundleInvalid,
    OrderBuild,
    OrderEncode,
    DeskOpen,
    PlistRender,
    Pipe,
    StdioDevNull,
    StdioStderr,
    PlistCreate,
    LaunchctlBootstrap,
    DeskGive,
    DeskHear,
    NotStarted,
    EndedBeforeStarted,
    CommitWrite,
}

impl LaunchStep {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StarterNotInstalled => "starter_not_installed",
            // Not a refusal: starter_bundle_invalid
            Self::StarterBundleInvalid => "starter_bundle_invalid",
            Self::OrderBuild => "order_build",
            Self::OrderEncode => "order_encode",
            Self::DeskOpen => "desk_open",
            Self::PlistRender => "plist_render",
            Self::Pipe => "pipe",
            Self::StdioDevNull => "stdio_devnull",
            Self::StdioStderr => "stdio_stderr",
            Self::PlistCreate => "plist_create",
            Self::LaunchctlBootstrap => "launchctl_bootstrap",
            Self::DeskGive => "desk_give",
            Self::DeskHear => "desk_hear",
            Self::NotStarted => "not_started",
            Self::EndedBeforeStarted => "ended_before_started",
            Self::CommitWrite => "commit_write",
        }
    }
}

/// Reason a starter launch attempt fell back before the caller committed.
///
/// `detail` holds only fixed step descriptions or OS error messages, never any
/// field from `Order`.
#[derive(Debug)]
pub struct LaunchFailure {
    pub step: LaunchStep,
    pub elapsed: Duration,
    pub os_code: Option<i32>,
    pub detail: String,
}

/// A process that the starter spawned and reported via `Report::Started`.
///
/// The child's `stdin` is connected to the read end of `stdin` and remains
/// closed to further work until the caller sends its launch packet or go-byte.
pub struct StartedProcess {
    pub pid: u32,
    pub stdin: File,
    pub desk: Desk,
    pub starter_token: AuditToken,
}

/// Outcome of loading and verifying the installed session starter bundle.
pub enum LoadStarterOutcome {
    /// This OS/architecture or caller is not eligible to use Dure's starter
    /// (for example, macOS < 15, non-arm64, or a dev/unsigned process).
    NotEligible,
    /// Caller is eligible, but the starter bundle has not been installed yet.
    MissingBundle,
    /// Caller is eligible, but the installed bundle failed signature or layout
    /// verification.
    InvalidBundle,
    /// Starter bundle verified and ready to accept an order.
    Ready(VerifiedStarter),
}

/// The verified identity of the session starter Dure will hand orders to.
///
/// Dure checks the starter bundle on disk before submitting the `launchd` job,
/// and then checks the live kernel Mach audit token of the process that asks
/// for the order before transferring any environment, arguments, or file
/// descriptors.
pub struct VerifiedStarter {
    executable: PathBuf,
    pinned_requirement: SecRequirement,
    code_hash: String,
    euid: u32,
    ruid: u32,
}

impl VerifiedStarter {
    pub fn load_installed() -> LoadStarterOutcome {
        if !cfg!(target_arch = "aarch64") || !macos_at_least_15() {
            return LoadStarterOutcome::NotEligible;
        }
        // Only start through the starter when this process already has Dure's
        // permissions and would be accepted by the starter's own caller check.
        let Some(own) = own_audit_token() else {
            return LoadStarterOutcome::NotEligible;
        };
        if !caller::may_ask(&own) {
            return LoadStarterOutcome::NotEligible;
        }
        let Some(app_path) = installed_starter_app_path() else {
            return LoadStarterOutcome::MissingBundle;
        };
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        match Self::verify_bundle(
            &app_path,
            dure_code_signature::released_starter!(),
            euid,
            ruid,
        ) {
            Some(starter) => LoadStarterOutcome::Ready(starter),
            None => LoadStarterOutcome::InvalidBundle,
        }
    }

    pub fn verify_bundle(
        app_path: &Path,
        requirement_source: &str,
        euid: u32,
        ruid: u32,
    ) -> Option<Self> {
        let meta = fs::symlink_metadata(app_path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        let requirement = requirement_source.parse::<SecRequirement>().ok()?;
        let code_hash =
            dure_code_signature::sealed_code_hash_without_entitlements(app_path, &requirement)?;
        if code_hash.is_empty()
            || !code_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        // Bake the verified on-disk CDHash directly into the runtime
        // requirement so `SecCodeCheckValidity` itself pins the live process
        // to this exact starter build.
        let pinned_requirement = format!("{requirement_source} and cdhash H\"{code_hash}\"")
            .parse::<SecRequirement>()
            .ok()?;
        let executable = app_path.join(STARTER_EXECUTABLE_REL);
        let exe_meta = fs::symlink_metadata(&executable).ok()?;
        if exe_meta.file_type().is_symlink() || !exe_meta.is_file() {
            return None;
        }
        Some(Self {
            executable,
            pinned_requirement,
            code_hash,
            euid,
            ruid,
        })
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// Reads the uppercase hyphenated Mach-O `LC_UUID` of this starter's
    /// executable (matching `session-starter.json`'s `build` field).
    pub fn build_uuid(&self) -> Option<String> {
        read_macho_uuid(&self.executable)
    }

    /// Whether the Mach audit token `token` belongs to the exact verified
    /// session starter running under this user, with hardened runtime, zero
    /// entitlements, matching CodeDirectory hash, and itself as its own
    /// responsible process (started by `launchd`, not under another app).
    pub fn trusts(&self, token: &AuditToken) -> bool {
        // Words 1 and 3 of `audit_token_t` are `euid` and `ruid`.
        token[1] == self.euid
            && token[3] == self.ruid
            && dure_code_signature::meets_hardened_without_entitlements(
                token,
                &self.pinned_requirement,
                &self.code_hash,
            )
            && caller::responsible_for(token) == Some(*token)
    }
}

/// Generates a unique `io.hebbian.ade.session.<hex>` `launchd` job label.
pub fn random_session_label() -> io::Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(format!(
        "{LABEL_PREFIX}{:032x}",
        u128::from_ne_bytes(random)
    ))
}

/// Validates that `order` encodes within the Mach order size limit and decodes
/// cleanly, without touching `Desk` or `launchd`.
pub fn validate_order(order: &Order) -> io::Result<()> {
    let encoded = order.encode()?;
    if encoded.len() > MAX_ORDER_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session starter order exceeds size limit",
        ));
    }
    Order::decode(&encoded).map(|_| ())
}

/// Submits a transient `launchd` starter job, hands over `order` with an
/// internal `stdin` pipe plus `stdout`/`stderr`, and waits for
/// `Report::Started`.
///
/// The handshake stops at `handshake_deadline`, and any cleanup `launchctl
/// bootout` is bounded by both `total_deadline` and `bootout_timeout` from when
/// cleanup begins. On any error before `Report::Started`, the `stdin` write end
/// is closed before `bootout` so a racing child reads EOF and exits without
/// acting.
#[allow(clippy::too_many_arguments)]
pub fn launch_via_launchd_until(
    starter_executable: &Path,
    order: &Order,
    stdout: OwnedFd,
    stderr: OwnedFd,
    trusts: impl Fn(&AuditToken) -> bool,
    started_at: Instant,
    handshake_deadline: Instant,
    total_deadline: Instant,
    bootout_timeout: Duration,
) -> Result<StartedProcess, LaunchFailure> {
    // Validate order encoding, size, and structure before touching `launchd` so
    // an oversized or malformed order never creates a transient job.
    if let Err(error) = validate_order(order) {
        return Err(LaunchFailure {
            step: LaunchStep::OrderEncode,
            elapsed: started_at.elapsed(),
            os_code: io_error_code(&error),
            detail: error.to_string(),
        });
    }
    let bootout_deadline = || total_deadline.min(Instant::now() + bootout_timeout);
    let desk = Desk::open().map_err(|error| LaunchFailure {
        step: LaunchStep::DeskOpen,
        elapsed: started_at.elapsed(),
        os_code: io_error_code(&error),
        detail: error.to_string(),
    })?;
    let Some(plist_xml) = render_launchd_plist(&order.label, starter_executable, desk.name())
    else {
        return Err(LaunchFailure {
            step: LaunchStep::PlistRender,
            elapsed: started_at.elapsed(),
            os_code: Some(libc::EINVAL),
            detail: "launchd plist inputs contain invalid bytes".to_string(),
        });
    };
    let (stdin_read, stdin_write) = cloexec_pipe().map_err(|error| LaunchFailure {
        step: LaunchStep::Pipe,
        elapsed: started_at.elapsed(),
        os_code: io_error_code(&error),
        detail: error.to_string(),
    })?;
    let plist_file = PlistFile::create(&plist_xml).map_err(|error| LaunchFailure {
        step: LaunchStep::PlistCreate,
        elapsed: started_at.elapsed(),
        os_code: io_error_code(&error),
        detail: error.to_string(),
    })?;

    let bootstrap_outcome = launchctl_bootstrap(plist_file.path(), handshake_deadline);
    // Delete the plist immediately after `launchctl bootstrap`; launchd does
    // not need it on disk once loaded.
    drop(plist_file);
    if let Err(error) = bootstrap_outcome {
        drop(stdin_write);
        drop(stdin_read);
        drop(stdout);
        drop(stderr);
        // Only remove the label when `launchctl bootstrap` actually spawned and
        // timed out right as launchd may have accepted the job.
        if error.spawned && (error.timed_out || Instant::now() >= handshake_deadline) {
            launchctl_bootout(&order.label, bootout_deadline());
        }
        return Err(LaunchFailure {
            step: LaunchStep::LaunchctlBootstrap,
            elapsed: started_at.elapsed(),
            os_code: error.os_code,
            detail: error.detail,
        });
    }

    let files = [stdin_read.as_fd(), stdout.as_fd(), stderr.as_fd()];
    let give_outcome = desk.give(order, files, trusts, handshake_deadline);
    // The starter now holds its own file descriptors (or `give` failed); close
    // our copies of the child's ends so pipe EOF works as expected.
    drop(stdin_read);
    drop(stdout);
    drop(stderr);
    let starter_token = match give_outcome {
        Ok(token) => token,
        Err(error) => {
            drop(stdin_write);
            launchctl_bootout(&order.label, bootout_deadline());
            return Err(LaunchFailure {
                step: LaunchStep::DeskGive,
                elapsed: started_at.elapsed(),
                os_code: io_error_code(&error),
                detail: error.to_string(),
            });
        }
    };

    match desk.hear(&starter_token, handshake_deadline) {
        Ok(Report::Started(pid)) => Ok(StartedProcess {
            pid,
            stdin: stdin_write,
            desk,
            starter_token,
        }),
        Ok(Report::NotStarted(code)) => {
            drop(stdin_write);
            launchctl_bootout(&order.label, bootout_deadline());
            Err(LaunchFailure {
                step: LaunchStep::NotStarted,
                elapsed: started_at.elapsed(),
                os_code: Some(code),
                detail: format!("starter reported NotStarted({code})"),
            })
        }
        Ok(Report::Ended(status)) => {
            drop(stdin_write);
            launchctl_bootout(&order.label, bootout_deadline());
            Err(LaunchFailure {
                step: LaunchStep::EndedBeforeStarted,
                elapsed: started_at.elapsed(),
                os_code: status.code().or_else(|| status.signal()),
                detail: format!("starter reported Ended({status}) before Started"),
            })
        }
        Err(error) => {
            // Close stdin without sending any payload so any child that raced
            // past the timeout reads EOF and exits without acting, then remove
            // the launchd job within the remaining total budget.
            drop(stdin_write);
            launchctl_bootout(&order.label, bootout_deadline());
            Err(LaunchFailure {
                step: LaunchStep::DeskHear,
                elapsed: started_at.elapsed(),
                os_code: io_error_code(&error),
                detail: error.to_string(),
            })
        }
    }
}

/// Removes a transient `launchd` job label if `deadline` has not passed.
pub fn launchctl_bootout(label: &str, deadline: Instant) {
    if Instant::now() >= deadline {
        return;
    }
    // SAFETY: `getuid` has no arguments and cannot fail.
    let service = format!("gui/{}/{label}", unsafe { libc::getuid() });
    let mut command = Command::new("/bin/launchctl");
    command
        .args(["bootout", &service])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = run_bounded(command, deadline);
}

pub fn current_umask() -> u32 {
    static UMASK_LOCK: Mutex<()> = Mutex::new(());
    let _guard = UMASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Temporarily tighten to 0o077 rather than 0 so no concurrent creation can
    // observe a more permissive mask.
    // SAFETY: `umask` has no pointer arguments and cannot fail.
    let previous = unsafe { libc::umask(0o077) };
    // SAFETY: restores the previous mask immediately.
    unsafe { libc::umask(previous) };
    u32::from(previous)
}

pub fn current_open_files_limit() -> u64 {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is valid writable storage for `getrlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 && limit.rlim_cur > 0 {
        limit.rlim_cur
    } else {
        1024
    }
}

pub fn cloexec_pipe() -> io::Result<(File, File)> {
    let mut fds = [-1; 2];
    // SAFETY: `fds` is a valid two-element buffer for `pipe(2)`.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both descriptors were just created by `pipe(2)` and have no other owner.
    let (read, write) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    for fd in [fds[0], fds[1]] {
        // SAFETY: `fd` is owned by `read` or `write` and valid for `F_SETFD`.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((read, write))
}

fn io_error_code(error: &io::Error) -> Option<i32> {
    error.raw_os_error().or_else(|| {
        if error.kind() == io::ErrorKind::TimedOut {
            Some(libc::ETIMEDOUT)
        } else {
            None
        }
    })
}

fn installed_starter_app_path() -> Option<PathBuf> {
    let home = env::var_os("HOME").filter(|value| !value.is_empty())?;
    let root = PathBuf::from(home).join(STARTER_INSTALL_SUBPATH);
    let canonical_root = fs::canonicalize(&root).ok()?;
    let candidate = root.join(STARTER_CURRENT_LINK).join(STARTER_APP_NAME);
    let canonical_app = fs::canonicalize(&candidate).ok()?;
    canonical_app
        .starts_with(&canonical_root)
        .then_some(canonical_app)
}

fn own_audit_token() -> Option<AuditToken> {
    let mut token = AuditToken::default();
    let mut count = TASK_AUDIT_TOKEN_COUNT;
    // SAFETY: `token` holds 8 `u32` words matching `TASK_AUDIT_TOKEN_COUNT`.
    let code = unsafe {
        task_info(
            mach_task_self(),
            TASK_AUDIT_TOKEN,
            token.as_mut_ptr().cast(),
            &mut count,
        )
    };
    (code == KERN_SUCCESS && count == TASK_AUDIT_TOKEN_COUNT).then_some(token)
}

fn macos_at_least_15() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        darwin_release()
            .and_then(|release| parse_darwin_major(&release))
            .is_some_and(|major| major >= MIN_DARWIN_MAJOR)
    })
}

fn darwin_release() -> Option<String> {
    let mut buffer = [0u8; 64];
    let mut size = buffer.len();
    // SAFETY: `kern.osrelease` is a valid C string and `buffer` is writable for
    // `size` bytes.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.osrelease".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || size == 0 {
        return None;
    }
    let slice = &buffer[..size.min(buffer.len())];
    CStr::from_bytes_until_nul(slice)
        .ok()?
        .to_str()
        .ok()
        .map(str::to_string)
}

fn parse_darwin_major(release: &str) -> Option<u32> {
    release.split('.').next()?.parse::<u32>().ok()
}

fn read_u32(bytes: &[u8], little_endian: bool) -> u32 {
    let array: [u8; 4] = bytes.try_into().expect("4 bytes");
    if little_endian {
        u32::from_le_bytes(array)
    } else {
        u32::from_be_bytes(array)
    }
}

/// Reads the uppercase hyphenated `LC_UUID` from a Mach-O executable (thin or
/// fat/universal), matching `xcrun dwarfdump --uuid` and `session-starter.json`.
pub fn read_macho_uuid(path: &Path) -> Option<String> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut magic_bytes = [0u8; 4];
    file.read_exact(&mut magic_bytes).ok()?;
    let magic = u32::from_be_bytes(magic_bytes);
    let slice_offset = match magic {
        0xfeed_face | 0xcefa_edfe | 0xfeed_facf | 0xcffa_edfe => 0u64,
        0xcafe_babe | 0xcafe_babf => find_fat_slice_offset(&mut file, magic == 0xcafe_babf)?,
        _ => return None,
    };
    read_thin_macho_uuid(&mut file, slice_offset)
}

fn find_fat_slice_offset(file: &mut File, wide: bool) -> Option<u64> {
    let mut count_bytes = [0u8; 4];
    file.read_exact(&mut count_bytes).ok()?;
    let count = u32::from_be_bytes(count_bytes);
    if count == 0 || count > 128 {
        return None;
    }
    let entry_size = if wide { 32usize } else { 20usize };
    let mut table = vec![0u8; entry_size.checked_mul(count as usize)?];
    file.read_exact(&mut table).ok()?;
    let mut first_offset = None;
    for chunk in table.chunks_exact(entry_size) {
        let cpu_type = u32::from_be_bytes(chunk[0..4].try_into().ok()?);
        let offset = if wide {
            u64::from_be_bytes(chunk[8..16].try_into().ok()?)
        } else {
            u64::from(u32::from_be_bytes(chunk[8..12].try_into().ok()?))
        };
        if first_offset.is_none() {
            first_offset = Some(offset);
        }
        if cpu_type == CPU_TYPE_ARM64 {
            return Some(offset);
        }
    }
    first_offset
}

fn read_thin_macho_uuid(file: &mut File, slice_offset: u64) -> Option<String> {
    file.seek(SeekFrom::Start(slice_offset)).ok()?;
    let mut header = [0u8; 32];
    file.read_exact(&mut header[..28]).ok()?;
    let magic = u32::from_be_bytes(header[0..4].try_into().ok()?);
    let (little_endian, is_64) = match magic {
        0xfeed_face => (false, false),
        0xcefa_edfe => (true, false),
        0xfeed_facf => (false, true),
        0xcffa_edfe => (true, true),
        _ => return None,
    };
    if is_64 {
        file.read_exact(&mut header[28..32]).ok()?;
    }
    let ncmds = read_u32(&header[16..20], little_endian);
    let sizeofcmds = read_u32(&header[20..24], little_endian) as usize;
    if sizeofcmds == 0 || sizeofcmds > MAX_MACHO_LOAD_COMMANDS_BYTES {
        return None;
    }
    let mut cmds = vec![0u8; sizeofcmds];
    file.read_exact(&mut cmds).ok()?;
    let mut cursor = 0usize;
    for _ in 0..ncmds {
        if cursor.checked_add(8).is_none_or(|end| end > cmds.len()) {
            return None;
        }
        let cmd = read_u32(&cmds[cursor..cursor + 4], little_endian);
        let cmdsize = read_u32(&cmds[cursor + 4..cursor + 8], little_endian) as usize;
        if cmdsize < 8
            || cursor
                .checked_add(cmdsize)
                .is_none_or(|end| end > cmds.len())
        {
            return None;
        }
        if cmd == LC_UUID {
            if cmdsize != 24 {
                return None;
            }
            let u = &cmds[cursor + 8..cursor + 24];
            return Some(format!(
                "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                u[0],
                u[1],
                u[2],
                u[3],
                u[4],
                u[5],
                u[6],
                u[7],
                u[8],
                u[9],
                u[10],
                u[11],
                u[12],
                u[13],
                u[14],
                u[15],
            ));
        }
        cursor += cmdsize;
    }
    None
}

fn render_launchd_plist(
    label: &str,
    starter_executable: &Path,
    service_name: &str,
) -> Option<String> {
    let exe = starter_executable.to_str()?;
    if exe.contains('\0') || label.contains('\0') || service_name.contains('\0') {
        return None;
    }
    Some(format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\">\n",
            "<dict>\n",
            "\t<key>Label</key>\n",
            "\t<string>{label}</string>\n",
            "\t<key>ProgramArguments</key>\n",
            "\t<array>\n",
            "\t\t<string>{exe}</string>\n",
            "\t\t<string>{service}</string>\n",
            "\t</array>\n",
            "\t<key>RunAtLoad</key>\n",
            "\t<true/>\n",
            "\t<key>KeepAlive</key>\n",
            "\t<false/>\n",
            "\t<key>AbandonProcessGroup</key>\n",
            "\t<true/>\n",
            "\t<key>ProcessType</key>\n",
            "\t<string>Interactive</string>\n",
            "</dict>\n",
            "</plist>\n",
        ),
        label = escape_xml(label),
        exe = escape_xml(exe),
        service = escape_xml(service_name),
    ))
}

fn escape_xml(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

struct PlistFile {
    path: PathBuf,
}

impl PlistFile {
    fn create(contents: &str) -> io::Result<Self> {
        let dir = private_plist_dir()?;
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let name = format!(
            "dure-session-starter-{:032x}.plist",
            u128::from_ne_bytes(random)
        );
        let path = dir.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        // Construct `Self` before writing so any write error removes the file
        // via `Drop`.
        let plist = Self { path };
        file.write_all(contents.as_bytes())?;
        Ok(plist)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PlistFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Returns a private, owner-only (`0700`) directory owned by `geteuid()` for
/// transient `launchd` plists without trusting `$TMPDIR`.
fn private_plist_dir() -> io::Result<PathBuf> {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if let Some(dir) = darwin_user_temp_dir().and_then(|dir| private_owned_dir(&dir, euid)) {
        return Ok(dir);
    }
    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::other("HOME is unavailable for private plist directory"))?;
    let fallback = PathBuf::from(home)
        .join(STARTER_INSTALL_SUBPATH)
        .join(".plists");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&fallback)?;
    let meta = fs::symlink_metadata(&fallback)?;
    if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private plist directory is not owned by the current user",
        ));
    }
    fs::set_permissions(&fallback, fs::Permissions::from_mode(0o700))?;
    Ok(fallback)
}

fn darwin_user_temp_dir() -> Option<PathBuf> {
    // SAFETY: `confstr` with null buffer returns required buffer size including NUL.
    let needed = unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 4096 {
        return None;
    }
    let mut buf = vec![0u8; needed];
    // SAFETY: `buf` is writable for `buf.len()` bytes.
    let written =
        unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    if written == 0 || written > buf.len() {
        return None;
    }
    let bytes = CStr::from_bytes_until_nul(&buf[..written]).ok()?.to_bytes();
    (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

fn private_owned_dir(path: &Path, euid: u32) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    let meta = fs::symlink_metadata(&canonical).ok()?;
    (!meta.file_type().is_symlink()
        && meta.is_dir()
        && meta.uid() == euid
        && (meta.mode() & 0o077) == 0)
        .then_some(canonical)
}

struct BoundedError {
    spawned: bool,
    timed_out: bool,
    os_code: Option<i32>,
    detail: String,
}

fn launchctl_bootstrap(plist_path: &Path, deadline: Instant) -> Result<(), BoundedError> {
    // SAFETY: `getuid` has no arguments and cannot fail.
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let mut command = Command::new("/bin/launchctl");
    command
        .arg("bootstrap")
        .arg(&domain)
        .arg(plist_path)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    run_bounded(command, deadline)
}

fn run_bounded(mut command: Command, deadline: Instant) -> Result<(), BoundedError> {
    if Instant::now() >= deadline {
        return Err(BoundedError {
            spawned: false,
            timed_out: true,
            os_code: Some(libc::ETIMEDOUT),
            detail: "timed out".to_string(),
        });
    }
    let mut child = command.spawn().map_err(|error| BoundedError {
        spawned: false,
        timed_out: false,
        os_code: error.raw_os_error(),
        detail: format!("spawn failed: {error}"),
    })?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(BoundedError {
                    spawned: true,
                    timed_out: false,
                    os_code: status.code().or_else(|| status.signal()),
                    detail: format!("exited with {status}"),
                });
            }
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(BoundedError {
                        spawned: true,
                        timed_out: true,
                        os_code: Some(libc::ETIMEDOUT),
                        detail: "timed out".to_string(),
                    });
                }
                thread::sleep(POLL_INTERVAL.min(remaining));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(BoundedError {
                    spawned: true,
                    timed_out: false,
                    os_code: error.raw_os_error(),
                    detail: format!("wait failed: {error}"),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darwin_major_version_check_gates_macos_15_and_newer() {
        assert_eq!(parse_darwin_major("23.6.0"), Some(23));
        assert_eq!(parse_darwin_major("24.0.0"), Some(24));
        assert_eq!(parse_darwin_major("25.7.3"), Some(25));
        assert_eq!(parse_darwin_major(""), None);
        assert!(parse_darwin_major("23.6.0").unwrap() < MIN_DARWIN_MAJOR);
        assert!(parse_darwin_major("24.0.0").unwrap() >= MIN_DARWIN_MAJOR);
    }

    #[test]
    fn launchd_plist_escapes_xml_and_sets_expected_keys() {
        let plist = render_launchd_plist(
            "io.hebbian.ade.session.abc123",
            Path::new("/Users/a&b/Library/Dure's <App>/Contents/MacOS/Dure"),
            "io.hebbian.ade.session-starter.0123456789abcdef0123456789abcdef",
        )
        .unwrap();
        assert!(plist.contains("<string>io.hebbian.ade.session.abc123</string>"));
        assert!(plist.contains(
            "<string>/Users/a&amp;b/Library/Dure&apos;s &lt;App&gt;/Contents/MacOS/Dure</string>"
        ));
        assert!(plist.contains("<key>AbandonProcessGroup</key>\n\t<true/>"));
        assert!(plist.contains("<key>ProcessType</key>\n\t<string>Interactive</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n\t<false/>"));
        assert!(!plist.contains("AssociatedBundleIdentifiers"));
    }

    #[test]
    fn verified_starter_rejects_unsigned_caller_and_non_starter_bundles() {
        let token = own_audit_token().unwrap();
        let req: SecRequirement = dure_code_signature::released_starter!().parse().unwrap();
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        let starter = VerifiedStarter {
            executable: PathBuf::from("/nonexistent"),
            pinned_requirement: req,
            code_hash: "a".repeat(40),
            euid,
            ruid,
        };
        assert!(!starter.trusts(&token));
        let mut wrong_euid = token;
        wrong_euid[1] = wrong_euid[1].wrapping_add(1);
        assert!(!starter.trusts(&wrong_euid));
        let mut wrong_ruid = token;
        wrong_ruid[3] = wrong_ruid[3].wrapping_add(1);
        assert!(!starter.trusts(&wrong_ruid));

        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Dure.app");
        let contents = app.join("Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::copy("/usr/bin/true", contents.join("MacOS/Dure")).unwrap();
        fs::write(
            contents.join("Info.plist"),
            "<plist version=\"1.0\"><dict>\
             <key>CFBundleExecutable</key><string>Dure</string>\
             <key>CFBundleIdentifier</key><string>io.hebbian.ade</string>\
             <key>CFBundleShortVersionString</key><string>0.0.1</string>\
             <key>CFBundleVersion</key><string>0</string>\
             <key>LSUIElement</key><true/>\
             </dict></plist>",
        )
        .unwrap();
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            VerifiedStarter::verify_bundle(
                &app,
                dure_code_signature::released_starter!(),
                euid,
                ruid
            )
            .is_none()
        );
    }

    #[test]
    fn plist_file_is_owner_only_and_removed_on_drop() {
        let path = {
            let plist = PlistFile::create("<plist/>").unwrap();
            let path = plist.path().to_path_buf();
            let meta = fs::symlink_metadata(&path).unwrap();
            assert!(meta.is_file());
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            path
        };
        assert!(!path.exists());
    }

    #[test]
    fn verified_starter_accepts_the_committed_signed_starter_bundle() {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../src-tauri/resources/session-starter/session-starter.tar");
        if !archive.is_file() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let status = Command::new("/usr/bin/tar")
            .args(["-xf"])
            .arg(&archive)
            .args(["-C"])
            .arg(root.path())
            .status()
            .unwrap();
        assert!(status.success());
        let app = root.path().join(STARTER_APP_NAME);
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        let verified = VerifiedStarter::verify_bundle(
            &app,
            dure_code_signature::released_starter!(),
            euid,
            ruid,
        )
        .expect("the committed signed session starter must pass production verification");
        assert_eq!(verified.code_hash.len(), 40);
        assert_eq!(verified.executable(), app.join(STARTER_EXECUTABLE_REL));
        let receipt_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../src-tauri/resources/session-starter/session-starter.json");
        let receipt_text = fs::read_to_string(&receipt_path).unwrap();
        let expected_uuid = receipt_text
            .lines()
            .find_map(|line| {
                let rest = line.trim().strip_prefix("\"build\": \"")?;
                rest.strip_suffix("\",").or_else(|| rest.strip_suffix('"'))
            })
            .expect("session-starter.json contains build UUID");
        assert_eq!(verified.build_uuid().as_deref(), Some(expected_uuid));
    }

    #[test]
    fn read_macho_uuid_parses_self_and_rejects_non_macho() {
        let own = std::env::current_exe().unwrap();
        let uuid = read_macho_uuid(&own).expect("test executable has a Mach-O LC_UUID");
        assert_eq!(uuid.len(), 36);
        assert!(
            uuid.chars()
                .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_lowercase() || ch == '-')
        );

        let root = tempfile::tempdir().unwrap();
        let bad = root.path().join("not-macho");
        fs::write(&bad, b"not a macho binary at all").unwrap();
        assert_eq!(read_macho_uuid(&bad), None);

        // Java class file shares 0xCAFEBABE magic but has invalid arch count (0x00000037).
        let class_file = root.path().join("Fake.class");
        fs::write(&class_file, b"\xCA\xFE\xBA\xBE\x00\x00\x00\x37").unwrap();
        assert_eq!(read_macho_uuid(&class_file), None);

        // Malformed thin Mach-O headers: cmdsize < 8, huge sizeofcmds, wrong LC_UUID size.
        let mut bad_cmdsize = vec![0u8; 40];
        bad_cmdsize[0..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
        bad_cmdsize[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        bad_cmdsize[20..24].copy_from_slice(&8u32.to_le_bytes());
        bad_cmdsize[32..36].copy_from_slice(&LC_UUID.to_le_bytes());
        bad_cmdsize[36..40].copy_from_slice(&4u32.to_le_bytes());
        let bad_cmd_path = root.path().join("bad-cmdsize");
        fs::write(&bad_cmd_path, &bad_cmdsize).unwrap();
        assert_eq!(read_macho_uuid(&bad_cmd_path), None);

        let mut huge_cmds = vec![0u8; 32];
        huge_cmds[0..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
        huge_cmds[16..20].copy_from_slice(&1u32.to_le_bytes());
        huge_cmds[20..24]
            .copy_from_slice(&((MAX_MACHO_LOAD_COMMANDS_BYTES as u32) + 1).to_le_bytes());
        let huge_path = root.path().join("huge-cmds");
        fs::write(&huge_path, &huge_cmds).unwrap();
        assert_eq!(read_macho_uuid(&huge_path), None);

        // Universal fat binary with x86_64 + arm64 slices selects the arm64 LC_UUID.
        let make_thin = |uuid: [u8; 16]| {
            let mut buf = vec![0u8; 32 + 24];
            buf[0..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
            buf[16..20].copy_from_slice(&1u32.to_le_bytes());
            buf[20..24].copy_from_slice(&24u32.to_le_bytes());
            buf[32..36].copy_from_slice(&LC_UUID.to_le_bytes());
            buf[36..40].copy_from_slice(&24u32.to_le_bytes());
            buf[40..56].copy_from_slice(&uuid);
            buf
        };
        let x86_slice = make_thin([0xAA; 16]);
        let arm_slice = make_thin([
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
            0xFF, 0x00,
        ]);
        let mut fat = Vec::new();
        fat.extend_from_slice(&0xcafe_babe_u32.to_be_bytes());
        fat.extend_from_slice(&2u32.to_be_bytes());
        let x86_offset = 8u32 + 40;
        let arm_offset = x86_offset + x86_slice.len() as u32;
        // x86_64 fat_arch entry
        fat.extend_from_slice(&0x0100_0007_u32.to_be_bytes());
        fat.extend_from_slice(&3u32.to_be_bytes());
        fat.extend_from_slice(&x86_offset.to_be_bytes());
        fat.extend_from_slice(&(x86_slice.len() as u32).to_be_bytes());
        fat.extend_from_slice(&0u32.to_be_bytes());
        // arm64 fat_arch entry
        fat.extend_from_slice(&CPU_TYPE_ARM64.to_be_bytes());
        fat.extend_from_slice(&0u32.to_be_bytes());
        fat.extend_from_slice(&arm_offset.to_be_bytes());
        fat.extend_from_slice(&(arm_slice.len() as u32).to_be_bytes());
        fat.extend_from_slice(&0u32.to_be_bytes());
        fat.extend_from_slice(&x86_slice);
        fat.extend_from_slice(&arm_slice);
        let fat_path = root.path().join("universal");
        fs::write(&fat_path, &fat).unwrap();
        assert_eq!(
            read_macho_uuid(&fat_path).as_deref(),
            Some("11223344-5566-7788-99AA-BBCCDDEEFF00")
        );
    }

    #[test]
    fn random_session_label_matches_starter_prefix_and_hex_format() {
        let label = random_session_label().unwrap();
        let rest = label.strip_prefix(LABEL_PREFIX).unwrap();
        assert_eq!(rest.len(), 32);
        assert!(
            rest.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
    }

    #[test]
    fn launch_via_launchd_rejects_malformed_order_without_touching_launchd() {
        let null_out = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let null_err = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let invalid_order = Order {
            label: "not-a-session-label".to_string(),
            folder: PathBuf::from("/"),
            umask: 0o022,
            open_files: 256,
            program: PathBuf::from("/bin/true"),
            arguments: vec![OsString::from("bad\0arg")],
            environment: vec![],
        };
        let started_at = Instant::now();
        let failure = launch_via_launchd_until(
            Path::new("/nonexistent/Dure"),
            &invalid_order,
            OwnedFd::from(null_out),
            OwnedFd::from(null_err),
            |_| false,
            started_at,
            started_at + Duration::from_millis(50),
            started_at + Duration::from_millis(100),
            Duration::from_millis(50),
        )
        .err()
        .expect("malformed order must fail before launchd");
        assert_eq!(failure.step, LaunchStep::OrderEncode);
    }

    #[test]
    fn launch_via_launchd_rejects_oversized_order_before_touching_launchd() {
        let null_out = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let null_err = OpenOptions::new().write(true).open("/dev/null").unwrap();
        let oversized_order = Order {
            label: format!("{LABEL_PREFIX}oversized"),
            folder: PathBuf::from("/"),
            umask: 0o022,
            open_files: 256,
            program: PathBuf::from("/bin/true"),
            arguments: vec![],
            environment: vec![(
                OsString::from("HUGE"),
                OsString::from("x".repeat(MAX_ORDER_BYTES + 1)),
            )],
        };
        let started_at = Instant::now();
        let failure = launch_via_launchd_until(
            Path::new("/nonexistent/Dure"),
            &oversized_order,
            OwnedFd::from(null_out),
            OwnedFd::from(null_err),
            |_| false,
            started_at,
            started_at + Duration::from_millis(50),
            started_at + Duration::from_millis(100),
            Duration::from_millis(50),
        )
        .err()
        .expect("oversized order must fail before launchd");
        assert_eq!(failure.step, LaunchStep::OrderEncode);
    }

    #[test]
    fn run_bounded_kills_and_reaps_a_slow_child_at_deadline() {
        let mut command = Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let started = Instant::now();
        let err = run_bounded(command, started + Duration::from_millis(80))
            .expect_err("slow command must time out");
        assert!(err.spawned);
        assert!(err.timed_out);
        assert_eq!(err.os_code, Some(libc::ETIMEDOUT));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
