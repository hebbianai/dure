//! Removes the folders of SSH routes that a process which ended first left.
//!
//! A route's folder goes with the route, but not where its process is killed.
//! It holds the names of the person's jump hosts, so a command that starts a
//! route looks for left ones, beside its own work. The desktop app does the
//! same when it starts.

use dure_private_files::LeftFolders;
use hmux_ssh_transport::RouteFolders;

/// Looks while the command goes on. One that ends first leaves the rest to the
/// next command.
pub(crate) fn remove_in_background() {
    let _ = std::thread::Builder::new()
        .name("hmux-left-routes".to_string())
        .spawn(|| {
            let folders = RouteFolders::of_this_account();
            let files: Vec<&str> = folders.files.iter().map(String::as_str).collect();
            LeftFolders {
                prefix: folders.prefix,
                files: &files,
                unchanged_for: folders.needed_for,
            }
            .remove_from(&folders.parent)
        });
}
