//! Read-only evidence for an exact local Host that lost every socket owner.

use crate::{
    EndpointKind, LocalProcessGenerationStatus, SessionDescriptor, probe_local_process_generation,
};

/// A failed handshake alone cannot authorize replacement. Prove a complete
/// socket-free descriptor census between two observations of the same live
/// process generation. Any socket, incomplete census or unsupported platform
/// preserves the source. This is not a probe of provider activity.
#[must_use]
pub fn local_host_socket_owner_absent(session: &SessionDescriptor) -> bool {
    session.endpoint.kind == EndpointKind::UnixSocket
        && socket_owner_absent(
            || probe_local_process_generation(&session.host_process).ok(),
            || process_has_socket(session.host_process.process_id),
        )
}

fn socket_owner_absent(
    mut generation: impl FnMut() -> Option<LocalProcessGenerationStatus>,
    census: impl FnOnce() -> Option<bool>,
) -> bool {
    generation() == Some(LocalProcessGenerationStatus::Live)
        && census() == Some(false)
        && generation() == Some(LocalProcessGenerationStatus::Live)
}

#[cfg(target_os = "macos")]
fn process_has_socket(pid: u32) -> Option<bool> {
    let files = crate::held_process::open_files(i32::try_from(pid).ok()?).ok()?;
    Some(
        files
            .iter()
            .any(|file| file.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32),
    )
}

#[cfg(any(target_os = "linux", test))]
fn scan_proc_fd_entries<I, F>(entries: I, mut read_link: F) -> Option<bool>
where
    I: IntoIterator<Item = std::io::Result<std::path::PathBuf>>,
    F: FnMut(&std::path::Path) -> std::io::Result<std::path::PathBuf>,
{
    for (index, entry) in entries.into_iter().enumerate() {
        if index >= 16_384 {
            return None;
        }
        let path = entry.ok()?;
        let target = match read_link(&path) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        if target
            .as_os_str()
            .as_encoded_bytes()
            .starts_with(b"socket:[")
        {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(target_os = "linux")]
fn process_has_socket(pid: u32) -> Option<bool> {
    let entries = std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    scan_proc_fd_entries(
        entries.map(|entry| entry.map(|entry| entry.path())),
        |path| std::fs::read_link(path),
    )
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn process_has_socket(_pid: u32) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_socket_free_live_generation_is_admitted() {
        for sockets in [None, Some(true), Some(false)] {
            for before in [
                None,
                Some(LocalProcessGenerationStatus::Absent),
                Some(LocalProcessGenerationStatus::Live),
            ] {
                for after in [
                    None,
                    Some(LocalProcessGenerationStatus::Absent),
                    Some(LocalProcessGenerationStatus::Live),
                ] {
                    let mut states = [before, after].into_iter();
                    assert_eq!(
                        socket_owner_absent(|| states.next().flatten(), || sockets),
                        sockets == Some(false)
                            && before == Some(LocalProcessGenerationStatus::Live)
                            && after == before,
                    );
                }
            }
        }
    }

    #[test]
    fn linux_fd_scan_skips_closed_descriptors_but_rejects_other_read_errors() {
        use std::io::{Error, ErrorKind};
        use std::path::PathBuf;

        let fds = || {
            [
                Ok(PathBuf::from("/proc/42/fd/0")),
                Ok(PathBuf::from("/proc/42/fd/3")),
                Ok(PathBuf::from("/proc/42/fd/4")),
            ]
        };

        assert_eq!(
            scan_proc_fd_entries(fds(), |path| match path.to_str() {
                Some("/proc/42/fd/0") => Ok(PathBuf::from("/dev/null")),
                Some("/proc/42/fd/3") => Err(Error::from(ErrorKind::NotFound)),
                Some("/proc/42/fd/4") => Ok(PathBuf::from("pipe:[99]")),
                other => panic!("unexpected path: {other:?}"),
            }),
            Some(false)
        );

        assert_eq!(
            scan_proc_fd_entries(fds(), |path| match path.to_str() {
                Some("/proc/42/fd/0") => Err(Error::from(ErrorKind::NotFound)),
                Some("/proc/42/fd/3") => Ok(PathBuf::from("socket:[12345]")),
                other => panic!("scan should stop at the socket, saw: {other:?}"),
            }),
            Some(true)
        );

        assert_eq!(
            scan_proc_fd_entries(fds(), |path| match path.to_str() {
                Some("/proc/42/fd/0") => Ok(PathBuf::from("/dev/null")),
                Some("/proc/42/fd/3") => Err(Error::from(ErrorKind::PermissionDenied)),
                other => panic!("scan should fail closed on PermissionDenied, saw: {other:?}"),
            }),
            None
        );

        assert_eq!(
            scan_proc_fd_entries(
                [
                    Ok(PathBuf::from("/proc/42/fd/0")),
                    Err(Error::from(ErrorKind::PermissionDenied)),
                ],
                |_| Ok(PathBuf::from("/dev/null")),
            ),
            None
        );
    }
}
