//! Whether the process at the other end of a backend connection is this
//! product's signed app, by its code signature (#1799).
//!
//! Every process that may connect runs as the backend's one user, so the
//! socket alone can't tell the app from an agent. On macOS the kernel names
//! the peer by its audit token, and the system checks that process's code
//! against the app's release requirement: this team's Developer ID and the
//! app's identifier. A build nobody can sign as this team, any other
//! platform, or a peer that has already exited is never the app.
//!
//! Whether this backend is itself a signed release decides whether a
//! terminal may give consent at all: on a signed macOS release only the app
//! asks the person.

/// What the backend could tell about the process that sent a request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum CallerSignature {
    /// Nothing was checked, or the check found no signed app.
    #[default]
    Unverified,
    /// The peer is this product's signed release app.
    ReleaseApp,
}

/// The team that signs releases, as `team/keystore.rs`'s requirement names
/// it in the app.
#[cfg(target_os = "macos")]
const TEAM: &str = "8L5WFHS4F9";

/// The signed release app: Developer ID, this team, the app's identifier.
#[cfg(target_os = "macos")]
fn release_requirement(identifier: &str) -> String {
    format!(
        "identifier \"{identifier}\" and anchor apple generic \
        and certificate 1[field.1.2.840.113635.100.6.2.6] \
        and certificate leaf[field.1.2.840.113635.100.6.1.13] \
        and certificate leaf[subject.OU] = \"{TEAM}\""
    )
}

/// Checks the peer of `fd`, a connected Unix socket.
#[cfg(target_os = "macos")]
pub(crate) fn of_peer(fd: std::os::fd::RawFd) -> CallerSignature {
    if macos::peer_satisfies(fd, &release_requirement("io.hebbian.ade")) {
        CallerSignature::ReleaseApp
    } else {
        CallerSignature::Unverified
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn of_peer(_fd: std::os::fd::RawFd) -> CallerSignature {
    CallerSignature::Unverified
}

/// Whether this backend runs as a signed release of this product.
#[cfg(target_os = "macos")]
pub(crate) fn this_backend_is_release() -> bool {
    static RELEASE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RELEASE.get_or_init(|| macos::self_satisfies(&release_requirement("dure-control-plane")))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn this_backend_is_release() -> bool {
    false
}

#[cfg(target_os = "macos")]
mod macos {
    use std::str::FromStr;

    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };

    /// `audit_token_t`: eight 32-bit words.
    const AUDIT_TOKEN_BYTES: usize = 32;

    fn peer_audit_token(fd: std::os::fd::RawFd) -> Option<[u8; AUDIT_TOKEN_BYTES]> {
        let mut token = [0_u8; AUDIT_TOKEN_BYTES];
        let mut length = AUDIT_TOKEN_BYTES as libc::socklen_t;
        // SAFETY: `token` is a writable buffer of `length` bytes, and the
        // kernel writes at most that many.
        let status = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                token.as_mut_ptr().cast(),
                &mut length,
            )
        };
        (status == 0 && length as usize == AUDIT_TOKEN_BYTES).then_some(token)
    }

    pub(super) fn peer_satisfies(fd: std::os::fd::RawFd, requirement: &str) -> bool {
        let Some(token) = peer_audit_token(fd) else {
            return false;
        };
        let Ok(requirement) = SecRequirement::from_str(requirement) else {
            return false;
        };
        let token = CFData::from_buffer(&token);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token.as_concrete_TypeRef());
        SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }

    pub(super) fn self_satisfies(requirement: &str) -> bool {
        let Ok(requirement) = SecRequirement::from_str(requirement) else {
            return false;
        };
        SecCode::for_self(Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }
}
