//! Chromium's ordinary writers inherit their leader's separate session.
use super::{BrowserEngineError, evidence::unconfirmed};
use hmux_client::ProcessDescriptor;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

pub(in crate::chromium) fn isolate(command: &mut Command) -> Result<(), BrowserEngineError> {
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

pub(super) fn boot_identity() -> Result<String, BrowserEngineError> {
    hmux_client::local_boot_identity().map_err(unconfirmed)
}

pub(super) fn writer(child: &Child) -> Result<ProcessDescriptor, BrowserEngineError> {
    let process = hmux_client::exact_local_process_generation(child.id()).map_err(unconfirmed)?;
    let pid = child.id() as libc::pid_t;
    // SAFETY: getsid only queries the session of the owned child.
    if unsafe { libc::getsid(pid) } != pid {
        return Err(unconfirmed("browser session ownership changed"));
    }
    Ok(process)
}

pub(super) fn writers_retired(process: &ProcessDescriptor) -> Result<bool, BrowserEngineError> {
    hmux_client::local_process_session_is_stably_empty(process).map_err(unconfirmed)
}
