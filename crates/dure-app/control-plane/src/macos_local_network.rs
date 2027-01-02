//! Backend-side macOS Local Network prompt and Host launch-mode inspection
//! (#4060 Slice 3).
//!
//! Since Slice 4 (`macos_starter_launch`), `dure-control-plane serve` runs
//! under Dure's pre-signed session starter via `launchd`. When the local
//! backend runs under that starter, sending the same single mDNS packet
//! (`224.0.0.251:5353`) directly from this backend triggers macOS's Local
//! Network prompt for the starter without adding a starter order or helper
//! binary.
//!
//! For `sessions.list`, macOS live Host PIDs are checked directly against
//! macOS's responsible-process mapping and the verified installed starter so
//! sessions started since `v0.3.104` require no new stored field.

use serde_json::{Value, json};

use crate::backend_dispatch_error::BackendDispatchError;

/// Platform capability advertised on macOS only (`control-plane-build-identity.json`).
pub(crate) const CAPABILITY: &str = "macos_local_network.v1";
/// Read-only check reporting whether this local backend runs under Dure's
/// verified session starter.
pub(crate) const STATUS_OPERATION: &str = "macos_local_network.status";
/// Sends one local-network mDNS packet from this local backend when it runs
/// under Dure's verified session starter, returning whether the packet went out.
pub(crate) const REQUEST_OPERATION: &str = "macos_local_network.request";
/// Optional `sessions.list` row field attached on macOS when a healthy Host
/// runs under Dure's verified session starter. Clients predating it ignore it.
#[cfg(any(target_os = "macos", test))]
pub(crate) const HOST_LAUNCH_MODE_FIELD: &str = "hostLaunchMode";
#[cfg(any(target_os = "macos", test))]
pub(crate) const LAUNCHD_STARTER_MODE: &str = "launchd_starter";

const SSH_GATEWAY_CAPABILITY: &str = "backend.transport.ssh_gateway";

fn ensure_local_request(required_capabilities: &[String]) -> Result<(), BackendDispatchError> {
    let has_capability = required_capabilities.iter().any(|cap| cap == CAPABILITY);
    let via_ssh_gateway = required_capabilities
        .iter()
        .any(|cap| cap == SSH_GATEWAY_CAPABILITY);
    if !has_capability || via_ssh_gateway {
        return Err(BackendDispatchError::terminal(
            "backend_operation_unavailable",
        ));
    }
    Ok(())
}

fn validate_request(body: &Value) -> Result<(), BackendDispatchError> {
    if body != &json!({ "schemaVersion": 1 }) {
        return Err(BackendDispatchError::terminal("request_invalid"));
    }
    Ok(())
}

/// Reports whether this local backend runs under Dure's verified session starter,
/// along with the active starter build UUID when under the starter.
pub(crate) async fn status(
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    ensure_local_request(required_capabilities)?;
    validate_request(body)?;
    let (under_starter, starter_build) =
        tokio::task::spawn_blocking(current_process_starter_status)
            .await
            .unwrap_or((false, None));
    Ok(format_status_response(under_starter, starter_build))
}

/// Sends one local-network mDNS packet from this backend when it runs under
/// Dure's verified session starter.
///
/// Measured on macOS 15.8.3, 26.7.3, and 27.0.1: `send_to("224.0.0.251:5353")`
/// returns `Ok` when already allowed, and `EHOSTUNREACH` both while macOS is
/// showing the prompt and after the person chose Don't Allow.
pub(crate) async fn request(
    required_capabilities: &[String],
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    ensure_local_request(required_capabilities)?;
    validate_request(body)?;
    let (under_starter, sent, starter_build) =
        tokio::task::spawn_blocking(request_if_under_starter)
            .await
            .unwrap_or((false, false, None));
    Ok(format_request_response(under_starter, sent, starter_build))
}

fn format_status_response(under_starter: bool, starter_build: Option<String>) -> Value {
    match starter_build {
        Some(build) if under_starter => json!({
            "schemaVersion": 1,
            "underStarter": true,
            "starterBuild": build,
        }),
        _ => json!({
            "schemaVersion": 1,
            "underStarter": under_starter,
        }),
    }
}

fn format_request_response(
    under_starter: bool,
    sent: bool,
    starter_build: Option<String>,
) -> Value {
    match starter_build {
        Some(build) if under_starter => json!({
            "schemaVersion": 1,
            "underStarter": true,
            "sent": sent,
            "starterBuild": build,
        }),
        _ => json!({
            "schemaVersion": 1,
            "underStarter": under_starter,
            "sent": sent,
        }),
    }
}

/// Extracts `(row_index, host_pid)` pairs for healthy rows in `sessions.list`.
#[cfg(any(target_os = "macos", test))]
fn healthy_host_candidates(rows: &[Value]) -> Vec<(usize, u32)> {
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            if row.get("health").and_then(Value::as_str) != Some("healthy") {
                return None;
            }
            let pid = row
                .pointer("/host_process/process_id")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|&pid| pid > 0)?;
            Some((index, pid))
        })
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn apply_starter_launch_modes(rows: &mut [Value], starter_indices: &[usize]) {
    for &index in starter_indices {
        if let Some(object) = rows.get_mut(index).and_then(Value::as_object_mut) {
            object.insert(
                HOST_LAUNCH_MODE_FIELD.to_string(),
                Value::String(LAUNCHD_STARTER_MODE.to_string()),
            );
        }
    }
}

/// Marks each healthy macOS session row whose live Host process is held
/// responsible by Dure's verified installed session starter.
pub(crate) async fn attach_host_launch_mode(rows: &mut [Value]) {
    #[cfg(target_os = "macos")]
    {
        let candidates = healthy_host_candidates(rows);
        if candidates.is_empty() {
            return;
        }
        let starter_indices =
            tokio::task::spawn_blocking(move || macos::classify_starter_hosts(&candidates))
                .await
                .unwrap_or_default();
        apply_starter_launch_modes(rows, &starter_indices);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = rows;
    }
}

fn current_process_starter_status() -> (bool, Option<String>) {
    #[cfg(target_os = "macos")]
    {
        macos::current_process_starter_status()
    }
    #[cfg(not(target_os = "macos"))]
    {
        (false, None)
    }
}

fn request_if_under_starter() -> (bool, bool, Option<String>) {
    #[cfg(target_os = "macos")]
    {
        macos::request_if_under_starter()
    }
    #[cfg(not(target_os = "macos"))]
    {
        (false, false, None)
    }
}

#[cfg(any(target_os = "macos", test))]
/// Returns the starter install root when `executable` has the installed
/// `<install_root>/<64-hex-sha256>/Dure.app/Contents/MacOS/Dure` layout.
fn starter_install_root(executable: &std::path::Path) -> Option<&std::path::Path> {
    let mut cursor = executable;
    for expected in ["Dure", "MacOS", "Contents", "Dure.app"] {
        if cursor.file_name().and_then(|name| name.to_str()) != Some(expected) {
            return None;
        }
        cursor = cursor.parent()?;
    }
    let version = cursor.file_name()?.to_str()?;
    let is_sha256 = version.len() == 64
        && version
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !is_sha256 {
        return None;
    }
    cursor.parent()
}

#[cfg(any(target_os = "macos", test))]
/// Whether `canonical_candidate` matches the currently installed starter
/// executable or an older `<sha256>/Dure.app/Contents/MacOS/Dure` copy in the
/// same starter install folder (so agents started under a previous starter
/// build still count as running under the starter).
fn executable_matches_installed_starter(
    canonical_candidate: &std::path::Path,
    expected_canonical: &std::path::Path,
) -> bool {
    if canonical_candidate == expected_canonical {
        return true;
    }
    let Some(expected_root) = starter_install_root(expected_canonical) else {
        return false;
    };
    starter_install_root(canonical_candidate) == Some(expected_root)
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{OsStr, c_void};
    use std::fs;
    use std::net::UdpSocket;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::Duration;

    use hmux_session_starter::caller;
    use hmux_session_starter::client::{AuditToken, LoadStarterOutcome, VerifiedStarter};
    use mach2::kern_return::KERN_SUCCESS;
    use mach2::task::task_info;
    use mach2::task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT};
    use mach2::traps::mach_task_self;

    type ResponsiblePidLookup = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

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

    pub(super) fn current_process_starter_status() -> (bool, Option<String>) {
        let LoadStarterOutcome::Ready(starter) = VerifiedStarter::load_installed() else {
            return (false, None);
        };
        let Some(own) = own_audit_token() else {
            return (false, None);
        };
        let Some(responsible) = caller::responsible_for(&own) else {
            return (false, None);
        };
        if !starter.trusts(&responsible) {
            return (false, None);
        }
        (true, starter.build_uuid())
    }

    fn send_local_network_probe_packet() -> bool {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            return false;
        };
        let _ = socket.set_write_timeout(Some(Duration::from_secs(1)));
        socket.send_to(&[0u8], "224.0.0.251:5353").is_ok()
    }

    pub(super) fn request_if_under_starter() -> (bool, bool, Option<String>) {
        let (under_starter, starter_build) = current_process_starter_status();
        if !under_starter {
            return (false, false, None);
        }
        (true, send_local_network_probe_packet(), starter_build)
    }

    pub(super) fn responsible_pid_lookup() -> Option<ResponsiblePidLookup> {
        // SAFETY: the symbol name is a valid NUL-terminated C string.
        let found = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        (!found.is_null()).then(|| {
            // SAFETY: `responsibility_get_pid_responsible_for_pid` takes and
            // returns a `libc::pid_t`.
            unsafe { std::mem::transmute::<*mut c_void, ResponsiblePidLookup>(found) }
        })
    }

    pub(super) fn lookup_responsible_pid(
        lookup: ResponsiblePidLookup,
        pid: libc::pid_t,
    ) -> Option<libc::pid_t> {
        if pid <= 0 {
            return None;
        }
        // SAFETY: `lookup` is `responsibility_get_pid_responsible_for_pid`;
        // clearing errno prevents reading stale state on failure.
        let responsible = unsafe {
            *libc::__error() = 0;
            lookup(pid)
        };
        (responsible > 0).then_some(responsible)
    }

    pub(super) fn process_uids(pid: libc::pid_t) -> Option<(u32, u32)> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let expected = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is valid writable storage of size `expected`.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                std::ptr::from_mut(&mut info).cast(),
                expected,
            )
        };
        (written == expected).then_some((info.pbi_uid, info.pbi_ruid))
    }

    pub(super) fn process_executable_matches(pid: libc::pid_t, expected_canonical: &Path) -> bool {
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: `buf` is writable for `buf.len()` bytes.
        let written = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        let Ok(len) = usize::try_from(written) else {
            return false;
        };
        if len == 0 || len > buf.len() {
            return false;
        }
        let path = Path::new(OsStr::from_bytes(&buf[..len]));
        if path == expected_canonical {
            return true;
        }
        fs::canonicalize(path).ok().is_some_and(|canonical| {
            super::executable_matches_installed_starter(&canonical, expected_canonical)
        })
    }

    pub(super) fn host_pid_under_starter(
        lookup: ResponsiblePidLookup,
        host_pid: u32,
        expected_euid: u32,
        expected_ruid: u32,
        starter_executable: &Path,
    ) -> bool {
        let Ok(pid) = libc::pid_t::try_from(host_pid) else {
            return false;
        };
        let Some(resp_pid) = lookup_responsible_pid(lookup, pid) else {
            return false;
        };
        if resp_pid == pid {
            return false;
        }
        if lookup_responsible_pid(lookup, resp_pid) != Some(resp_pid) {
            return false;
        }
        process_uids(resp_pid) == Some((expected_euid, expected_ruid))
            && process_executable_matches(resp_pid, starter_executable)
    }

    pub(super) fn classify_starter_hosts(candidates: &[(usize, u32)]) -> Vec<usize> {
        let LoadStarterOutcome::Ready(starter) = VerifiedStarter::load_installed() else {
            return Vec::new();
        };
        let Some(lookup) = responsible_pid_lookup() else {
            return Vec::new();
        };
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        let starter_exe = starter.executable();
        candidates
            .iter()
            .filter_map(|&(index, host_pid)| {
                host_pid_under_starter(lookup, host_pid, euid, ruid, starter_exe).then_some(index)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_caps() -> Vec<String> {
        vec![CAPABILITY.to_string()]
    }

    #[tokio::test]
    async fn status_and_request_reject_invalid_bodies() {
        let caps = local_caps();
        for bad in [
            json!({}),
            json!({ "schemaVersion": 2 }),
            json!({ "schemaVersion": 1, "extra": true }),
        ] {
            let status_err = status(&caps, &bad).await.unwrap_err();
            assert_eq!(status_err.code, "request_invalid");
            let request_err = request(&caps, &bad).await.unwrap_err();
            assert_eq!(request_err.code, "request_invalid");
        }
    }

    #[tokio::test]
    async fn status_and_request_reject_ssh_gateway_and_missing_capability() {
        let body = json!({ "schemaVersion": 1 });
        for rejected in [
            vec![],
            vec![CAPABILITY.to_string(), SSH_GATEWAY_CAPABILITY.to_string()],
            vec![SSH_GATEWAY_CAPABILITY.to_string()],
        ] {
            assert_eq!(
                status(&rejected, &body).await.unwrap_err().code,
                "backend_operation_unavailable"
            );
            assert_eq!(
                request(&rejected, &body).await.unwrap_err().code,
                "backend_operation_unavailable"
            );
        }
    }

    #[tokio::test]
    async fn status_and_request_report_not_under_starter_in_dev_tests() {
        let caps = local_caps();
        let status_res = status(&caps, &json!({ "schemaVersion": 1 })).await.unwrap();
        assert_eq!(
            status_res,
            json!({ "schemaVersion": 1, "underStarter": false })
        );
        let request_res = request(&caps, &json!({ "schemaVersion": 1 }))
            .await
            .unwrap();
        assert_eq!(
            request_res,
            json!({ "schemaVersion": 1, "underStarter": false, "sent": false })
        );
    }

    #[test]
    fn responses_include_starter_build_only_when_under_starter_with_uuid() {
        let uuid = "11111111-2222-3333-4444-5555555555AA".to_string();
        assert_eq!(
            format_status_response(true, Some(uuid.clone())),
            json!({ "schemaVersion": 1, "underStarter": true, "starterBuild": uuid })
        );
        assert_eq!(
            format_status_response(true, None),
            json!({ "schemaVersion": 1, "underStarter": true })
        );
        assert_eq!(
            format_status_response(false, Some("11111111-2222-3333-4444-5555555555AA".into())),
            json!({ "schemaVersion": 1, "underStarter": false })
        );
        assert_eq!(
            format_request_response(
                true,
                true,
                Some("11111111-2222-3333-4444-5555555555AA".into())
            ),
            json!({
                "schemaVersion": 1,
                "underStarter": true,
                "sent": true,
                "starterBuild": "11111111-2222-3333-4444-5555555555AA"
            })
        );
        assert_eq!(
            format_request_response(
                false,
                false,
                Some("11111111-2222-3333-4444-5555555555AA".into())
            ),
            json!({ "schemaVersion": 1, "underStarter": false, "sent": false })
        );
    }

    #[tokio::test]
    async fn wire_connection_admits_status_before_authority_and_rejects_ssh_gateway() {
        use std::sync::Arc;

        use crate::service_fixture::{
            exchange_over_test_connection, fixture, make_fixture_mutation_authority,
            request_over_test_connection, test_request,
        };
        use crate::{BACKEND_ERROR_KIND, BACKEND_RESPONSE_KIND};

        let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
        assert!(!state.is_mutation_authority());

        let pre_authority_state = Arc::new(state);
        let status_res = request_over_test_connection(
            Arc::clone(&pre_authority_state),
            STATUS_OPERATION,
            CAPABILITY,
            json!({ "schemaVersion": 1 }),
        )
        .await;
        assert_eq!(status_res["kind"], BACKEND_RESPONSE_KIND);
        assert_eq!(
            status_res["result"],
            json!({ "schemaVersion": 1, "underStarter": false })
        );

        let pre_authority_request = request_over_test_connection(
            Arc::clone(&pre_authority_state),
            REQUEST_OPERATION,
            CAPABILITY,
            json!({ "schemaVersion": 1 }),
        )
        .await;
        assert_eq!(pre_authority_request["kind"], BACKEND_ERROR_KIND);
        assert_eq!(pre_authority_request["error"]["code"], "recovering");

        state = Arc::try_unwrap(pre_authority_state)
            .ok()
            .expect("single owner after pre-authority checks");
        make_fixture_mutation_authority(&mut state);
        let state = Arc::new(state);

        let ok_request = request_over_test_connection(
            Arc::clone(&state),
            REQUEST_OPERATION,
            CAPABILITY,
            json!({ "schemaVersion": 1 }),
        )
        .await;
        assert_eq!(ok_request["kind"], BACKEND_RESPONSE_KIND);
        assert_eq!(
            ok_request["result"],
            json!({ "schemaVersion": 1, "underStarter": false, "sent": false })
        );

        for operation in [STATUS_OPERATION, REQUEST_OPERATION] {
            let wire = test_request(
                &state,
                operation,
                &[CAPABILITY, SSH_GATEWAY_CAPABILITY],
                json!({ "schemaVersion": 1 }),
            );
            let raw = exchange_over_test_connection(Arc::clone(&state), &wire).await;
            let response: Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(response["kind"], BACKEND_ERROR_KIND);
            assert_eq!(response["error"]["code"], "backend_operation_unavailable");
        }
    }

    #[test]
    fn healthy_host_candidates_filters_to_live_positive_pids_and_applies_mode() {
        let mut rows = vec![
            json!({ "session_id": "s1", "health": "healthy", "host_process": { "process_id": 101 } }),
            json!({ "session_id": "s2", "health": "exited", "host_process": { "process_id": 102 } }),
            json!({ "session_id": "s3", "health": "unprobed", "host_process": { "process_id": 103 } }),
            json!({ "session_id": "s4", "health": "healthy", "host_process": { "process_id": 0 } }),
            json!({ "session_id": "s5", "health": "healthy", "host_process": { "process_id": 105 } }),
            json!({ "session_id": "s6", "health": "healthy" }),
        ];
        assert_eq!(healthy_host_candidates(&rows), vec![(0, 101), (4, 105)]);
        apply_starter_launch_modes(&mut rows, &[4]);
        assert!(rows[0].get(HOST_LAUNCH_MODE_FIELD).is_none());
        assert_eq!(
            rows[4].get(HOST_LAUNCH_MODE_FIELD),
            Some(&json!(LAUNCHD_STARTER_MODE))
        );
    }

    #[test]
    fn installed_starter_match_counts_previous_sha256_versions_in_same_root() {
        let root =
            std::path::Path::new("/Users/tester/.local/share/hebbian-ide-cli/session-starter");
        let old_sha = "a".repeat(64);
        let current_sha = "b".repeat(64);
        let current_exe = root.join(&current_sha).join("Dure.app/Contents/MacOS/Dure");
        let old_exe = root.join(&old_sha).join("Dure.app/Contents/MacOS/Dure");

        assert!(executable_matches_installed_starter(
            &current_exe,
            &current_exe
        ));
        assert!(executable_matches_installed_starter(&old_exe, &current_exe));

        // Different install root, non-sha256 directory, uppercase hex, or wrong binary name are rejected.
        let other_root_exe = std::path::Path::new("/tmp/session-starter")
            .join(&old_sha)
            .join("Dure.app/Contents/MacOS/Dure");
        assert!(!executable_matches_installed_starter(
            &other_root_exe,
            &current_exe
        ));
        assert!(!executable_matches_installed_starter(
            &root.join("current/Dure.app/Contents/MacOS/Dure"),
            &current_exe
        ));
        assert!(!executable_matches_installed_starter(
            &root
                .join("A".repeat(64))
                .join("Dure.app/Contents/MacOS/Dure"),
            &current_exe
        ));
        assert!(!executable_matches_installed_starter(
            &root.join(&old_sha).join("Dure.app/Contents/MacOS/Other"),
            &current_exe
        ));
        assert!(!executable_matches_installed_starter(
            &root.join(&old_sha).join("Other.app/Contents/MacOS/Dure"),
            &current_exe
        ));
        // Arbitrary expected path outside the versioned layout matches only itself.
        let plain = std::path::Path::new("/nonexistent/starter/Dure");
        assert!(executable_matches_installed_starter(plain, plain));
        assert!(!executable_matches_installed_starter(&old_exe, plain));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_process_inspection_identifies_self_and_handles_100_pids_quickly() {
        let lookup = macos::responsible_pid_lookup().expect("responsibility lookup on macOS");
        let me = std::process::id();
        let me_pid = libc::pid_t::try_from(me).unwrap();
        // SAFETY: `geteuid` and `getuid` have no arguments and cannot fail.
        let (euid, ruid) = unsafe { (libc::geteuid(), libc::getuid()) };
        assert_eq!(macos::process_uids(me_pid), Some((euid, ruid)));
        let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        assert!(macos::process_executable_matches(me_pid, &exe));
        assert!(!macos::process_executable_matches(
            me_pid,
            std::path::Path::new("/nonexistent/starter/Dure")
        ));
        assert!(macos::lookup_responsible_pid(lookup, me_pid).is_some());

        // Measure 100 lookups against our own PID (worst-case non-matching path).
        let started = std::time::Instant::now();
        for _ in 0..100 {
            assert!(!macos::host_pid_under_starter(
                lookup,
                me,
                euid,
                ruid,
                std::path::Path::new("/nonexistent/starter/Dure"),
            ));
        }
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "100 host responsibility checks took {:?}",
            started.elapsed()
        );
    }
}
