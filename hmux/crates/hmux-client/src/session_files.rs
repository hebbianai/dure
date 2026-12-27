//! Resolve staged file references on the machine that owns the session.
//! A foreground SSH command changes the filesystem in which pasted paths resolve.
//! Both the desktop and the remote CLI use this owner; terminal titles are never routes.
//!
//! One session generation is checked the same way on every system (`Fence`).
//! How its terminal's SSH is found, and what happens to the files then, is the
//! system's own: `unix.rs` copies them to the server, `windows.rs` refuses them.

use crate::{
    LocalProcessGenerationStatus, LocalSessionCatalog, SessionDescriptor, SessionSelector,
    probe_local_process_generation,
};
use std::path::Path;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix::route;
#[cfg(windows)]
use windows::route;

/// The most files one [`route_files`] call routes.
pub const MAX_FILES: usize = 5;
/// The most bytes the files of one [`route_files`] call carry over SSH.
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;

/// The session generation a route was asked for.
struct Fence<'a> {
    catalog: &'a LocalSessionCatalog,
    session: SessionDescriptor,
}

impl Fence<'_> {
    /// Refuse once the session, its Host or its provider process is another one.
    fn check(&self) -> Result<(), String> {
        let current = self
            .catalog
            .find(&SessionSelector::new(
                &self.session.session_id,
                Some(self.session.workspace_id.clone()),
            ))
            .map_err(|e| e.to_string())?;
        if !current.same_generation(&self.session)
            || probe_local_process_generation(&self.session.host_process)
                .map_err(|e| e.to_string())?
                != LocalProcessGenerationStatus::Live
            || probe_local_process_generation(&self.session.provider_process)
                .map_err(|e| e.to_string())?
                != LocalProcessGenerationStatus::Live
        {
            return Err("session_file_session_changed".into());
        }
        Ok(())
    }

    /// The process the session's terminal was started with.
    fn terminal_process_id(&self) -> u32 {
        self.session.provider_process.process_id
    }
}

/// Staged paths already exist on this Host. Resolve them through its foreground
/// SSH connection if present, and refuse delivery after any session/route change.
pub fn route_files(
    catalog: &LocalSessionCatalog,
    selector: &SessionSelector,
    terminal_epoch: &str,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    route_files_while(catalog, selector, terminal_epoch, paths, || true)
}

/// [`route_files`] for as long as `wanted` says so, which is asked right before each
/// copy to another machine (`session_file_not_wanted`).
pub fn route_files_while(
    catalog: &LocalSessionCatalog,
    selector: &SessionSelector,
    terminal_epoch: &str,
    paths: Vec<String>,
    wanted: impl Fn() -> bool,
) -> Result<Vec<String>, String> {
    if paths.is_empty()
        || paths.len() > MAX_FILES
        || paths
            .iter()
            .any(|path| !Path::new(path).is_absolute() || path.chars().any(char::is_control))
    {
        return Err("session_file_paths_invalid".into());
    }
    let session = catalog.find(selector).map_err(|e| e.to_string())?;
    if session.terminal_epoch != terminal_epoch {
        return Err("session_file_session_changed".into());
    }
    let fence = Fence { catalog, session };
    fence.check()?;
    route(&fence, paths, wanted)
}
