//! Giving the files this computer saved for a session to the session's
//! program, where that program reads them (`hmux_client::session_files`):
//! the same paths while it runs here, a copy of its own on the other machine
//! once its terminal runs SSH there.
//!
//! One route for every file a phone hands a session: the pictures of a
//! prompt (`prompt_images`, through `conversation`) and a picture pasted into
//! its terminal (`session_file`). Each is fenced to the provider process the
//! phone was looking at.

use hmux_client::LocalSessionCatalog;

/// Whether this computer routes a saved file to where a session's program
/// reads it: on Unix only. Elsewhere no route is known, and a file's path
/// could name another machine's file once the terminal runs SSH, so none is
/// given.
pub(crate) const ROUTES_FILES: bool = cfg!(unix);

/// Why the files were not given to the session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotRouted {
    /// The session, its process or the SSH hop in its terminal is no longer
    /// the one the request named.
    Changed,
    /// The route failed: its code, without the detail after it, since an SSH
    /// hop's error carries its whole stderr.
    Failed(String),
}

/// The paths `paths` are read by in the session's program, for the provider
/// process `terminal_epoch` names.
pub(crate) fn route_files(
    catalog: &LocalSessionCatalog,
    workspace_id: &str,
    session_id: &str,
    terminal_epoch: &str,
    paths: Vec<String>,
) -> Result<Vec<String>, NotRouted> {
    route(catalog, workspace_id, session_id, terminal_epoch, paths).map_err(|error| {
        match error.split(':').next().unwrap_or_default() {
            "session_file_session_changed"
            | "session_file_process_changed"
            | "session_file_ssh_changed" => NotRouted::Changed,
            code => NotRouted::Failed(code.chars().take(120).collect()),
        }
    })
}

#[cfg(unix)]
fn route(
    catalog: &LocalSessionCatalog,
    workspace_id: &str,
    session_id: &str,
    terminal_epoch: &str,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    hmux_client::session_files::route_files(
        catalog,
        &hmux_client::SessionSelector::new(session_id, Some(workspace_id.to_string())),
        terminal_epoch,
        paths,
    )
}

#[cfg(not(unix))]
fn route(
    _catalog: &LocalSessionCatalog,
    _workspace_id: &str,
    _session_id: &str,
    _terminal_epoch: &str,
    _paths: Vec<String>,
) -> Result<Vec<String>, String> {
    Err("session_file_route_unsupported".into())
}
