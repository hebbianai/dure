//! The folder of what the app carries.

use std::path::PathBuf;

use tauri::{Manager, Runtime};

/// On Windows Tauri spells it `\\?\C:\…`, which Node can't load a program from.
pub(crate) fn resource_dir<R: Runtime>(app: &impl Manager<R>) -> tauri::Result<PathBuf> {
    let folder = app.path().resource_dir()?;
    Ok(dunce::simplified(&folder).to_path_buf())
}
