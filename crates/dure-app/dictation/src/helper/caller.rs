//! Who may have the microphone's sound: Dure's app, and nothing else that
//! runs as the person. Being signed by Dure's team is not enough: `hmux` and
//! the other programs Dure brings along are too, and anybody can start them.

use dure_code_signature::AuditToken;

/// The released app: Developer ID, this team, this one program.
#[cfg(not(feature = "development-caller"))]
const DURE: &str = concat!(
    "identifier \"io.hebbian.ade\" and anchor apple generic",
    " and certificate 1[field.1.2.840.113635.100.6.2.6]",
    " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
    " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
);

#[cfg(not(feature = "development-caller"))]
pub fn is_dure(token: &AuditToken) -> bool {
    DURE.parse()
        .is_ok_and(|dure| dure_code_signature::meets(token, &dure))
        && dure_code_signature::hardened(token)
}

/// A build from a checkout has no signature to go by. Its helper serves only
/// the app that the same checkout built. The release refuses a helper that
/// holds this mark (scripts/lib/macos-dictation-helper.mjs).
#[cfg(feature = "development-caller")]
pub fn is_dure(token: &AuditToken) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    const CHECKOUT: &str = concat!("dure-development-caller:", env!("DURE_DICTATION_CHECKOUT"));
    unsafe extern "C" {
        fn proc_pidpath_audittoken(
            token: *const AuditToken,
            buffer: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let mut buffer = [0u8; 4096];
    // SAFETY: the token is eight words as the call reads them, and the buffer
    // is writable for the size it is given.
    let length =
        unsafe { proc_pidpath_audittoken(token, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let Ok(length) = usize::try_from(length) else {
        return false;
    };
    let program = std::path::Path::new(std::ffi::OsStr::from_bytes(&buffer[..length]));
    let target = std::path::Path::new(
        std::hint::black_box(CHECKOUT).trim_start_matches("dure-development-caller:"),
    )
    .join("src-tauri/target");
    program.starts_with(target) && program.file_name() == Some("dure".as_ref())
}

#[cfg(all(test, not(feature = "development-caller")))]
mod tests {
    use std::os::fd::AsFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    use hmux_local_platform::local_peer_identity::socket_peer_audit_token;

    use super::*;

    #[test]
    fn a_program_that_is_not_the_released_app_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("this");
        let _this = UnixListener::bind(&socket).unwrap();
        let seen = UnixStream::connect(&socket).unwrap();
        let token = socket_peer_audit_token(seen.as_fd()).unwrap();
        // A rule that did not parse would refuse the released app as well.
        let dure = DURE.parse().expect("a code requirement");
        assert!(!dure_code_signature::meets(&token, &dure));
        assert!(!is_dure(&token));
    }
}
